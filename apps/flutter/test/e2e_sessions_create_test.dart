// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend sessions.create roundtrip with the real DaemonClient
// over an in-memory ScriptedTransport. No socket, no daemon, no device.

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

/// Connects [client] over [fake] through auth + the core.status probe.
Future<void> _connect(DaemonClient client, ScriptedTransport fake) async {
  final connecting = client.connect(
    const ConnectionSettings(authToken: 'tok'),
  );
  await _pump();
  expect(fake.sent, hasLength(1));
  expect(jsonDecode(fake.sent.first), <String, dynamic>{
    'type': 'auth',
    'authToken': 'tok',
  });

  fake.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(fake.sent[1]) as Map<String, dynamic>;
  expect(probe['type'], 'rpc');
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

DaemonClient _client(ScriptedTransport fake) => DaemonClient(
  transportFactory: () => fake,
  authTimeout: const Duration(seconds: 2),
  rpcTimeout: const Duration(seconds: 2),
);

void main() {
  test('sessionsCreate emits sessions.create verb and decodes the reply',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Typed wrapper: capture the outgoing frame, then answer it.
    final sentBefore = fake.sent.length;
    final result = client.sessionsCreate(
      title: 'Hello',
      characterId: 'char-1',
      universeId: 'uni-1',
      metadata: const <String, dynamic>{'mood': 'curious', 'turn': 3},
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'sessions.create');
    expect(frame['payload'], <String, dynamic>{
      'title': 'Hello',
      'characterId': 'char-1',
      'universeId': 'uni-1',
      'metadata': <String, dynamic>{'mood': 'curious', 'turn': 3},
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'sessions.create',
        'ok': true,
        'data': <String, dynamic>{
          'sessionId': 'sess-42',
          'title': 'Hello',
          'createdAt': 1700000000000,
          'updatedAt': 1700000001234,
          'metadata': <String, dynamic>{
            'characterId': 'char-1',
            'universeId': 'uni-1',
            'mood': 'curious',
          },
        },
        'id': frame['id'],
      }),
    );

    final created = await result;
    expect(created.sessionId, 'sess-42');
    expect(created.title, 'Hello');
    expect(created.createdAt, 1700000000000);
    expect(created.updatedAt, 1700000001234);
    expect(created.metadata, <String, dynamic>{
      'characterId': 'char-1',
      'universeId': 'uni-1',
      'mood': 'curious',
    });
  });

  test('sessionsCreate omits empty optionals and promotes an error reply',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Edge: no title/characterId/universeId/metadata -> empty payload.
    // Error reply -> DaemonClientException via _callOk.
    final result = client.sessionsCreate();
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'sessions.create');
    expect(frame['payload'], <String, dynamic>{});

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'sessions.create',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'create_failed',
          'message': 'could not create session',
        },
        'id': frame['id'],
      }),
    );

    await expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'create_failed')
            .having((e) => e.message, 'message', 'could not create session'),
      ),
    );
  });
}
