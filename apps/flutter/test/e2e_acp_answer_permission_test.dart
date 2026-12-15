// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend acp.answer_permission roundtrip with the real
// DaemonClient over an in-memory ScriptedTransport. No socket, no daemon,
// no device.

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

void main() {
  test('acpAnswerPermission emits acp.answer_permission and decodes the reply',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Typed wrapper: capture the outgoing frame, then answer it.
    final sentBefore = fake.sent.length;
    final result = client.acpAnswerPermission(
      requestId: 'req-7',
      decision: 'allow_once',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.answer_permission');
    expect(frame['payload'], <String, dynamic>{
      'requestId': 'req-7',
      'decision': 'allow_once',
    });
    expect(frame['id'], isA<int>());

    // Daemon reply shape (gateway.rs acp.answer_permission handler):
    // {ok, requestId, decision} with the decision echoed as sent.
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.answer_permission',
        'ok': true,
        'data': <String, dynamic>{
          'ok': true,
          'requestId': 'req-7',
          'decision': 'allow_once',
        },
        'id': frame['id'],
      }),
    );

    final decoded = await result;
    expect(decoded.ok, isTrue);
    expect(decoded.requestId, 'req-7');
    expect(decoded.decision, 'allow_once');
  });

  test('Reversed permission replies correlate by request', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final resultA = client.acpAnswerPermission(
      requestId: 'req-a',
      decision: 'allow_once',
    );
    final resultB = client.acpAnswerPermission(
      requestId: 'req-b',
      decision: 'deny',
    );
    await _pump();

    final frameA = jsonDecode(fake.sent[fake.sent.length - 2]) as Map<String, dynamic>;
    final frameB = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frameA['payload'], {'requestId': 'req-a', 'decision': 'allow_once'});
    expect(frameB['payload'], {'requestId': 'req-b', 'decision': 'deny'});
    expect(frameA['id'], isNot(frameB['id']));

    void reply(Map<String, dynamic> frame, String requestId, String decision) {
      fake.receive(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'acp.answer_permission',
          'ok': true,
          'data': <String, dynamic>{
            'ok': true,
            'requestId': requestId,
            'decision': decision,
          },
          'id': frame['id'],
        }),
      );
    }

    reply(frameB, 'req-b', 'deny');
    reply(frameA, 'req-a', 'allow_once');

    final decodedA = await resultA;
    final decodedB = await resultB;
    expect(decodedA.requestId, 'req-a');
    expect(decodedA.decision, 'allow_once');
    expect(decodedB.requestId, 'req-b');
    expect(decodedB.decision, 'deny');
  });

  test('acpAnswerPermission promotes an error reply', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpAnswerPermission(
      requestId: 'no-such-request',
      decision: 'allow_once',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.answer_permission');
    expect(frame['payload'], <String, dynamic>{
      'requestId': 'no-such-request',
      'decision': 'allow_once',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.answer_permission',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'rpc_error',
          'message': 'no pending permission request with id no-such-request',
        },
        'id': frame['id'],
      }),
    );

    await expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'rpc_error')
            .having(
              (e) => e.message,
              'message',
              'no pending permission request with id no-such-request',
            ),
      ),
    );
  });

  test('acpAnswerPermission recovers after a rejected call with no stale result',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final rejected = client.acpAnswerPermission(
      requestId: 'req-stale',
      decision: 'deny',
    );
    await _pump();
    final rejectedFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.answer_permission',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'rpc_error',
          'message': 'no pending permission request with id req-stale',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(rejected, throwsA(isA<DaemonClientException>()));

    final recovered = client.acpAnswerPermission(
      requestId: 'req-next',
      decision: 'allow_session',
    );
    await _pump();
    final recoveredFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(recoveredFrame['action'], 'acp.answer_permission');
    expect(recoveredFrame['payload'], <String, dynamic>{
      'requestId': 'req-next',
      'decision': 'allow_session',
    });
    expect(recoveredFrame['id'], isNot(rejectedFrame['id']));

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.answer_permission',
        'ok': true,
        'data': <String, dynamic>{
          'ok': true,
          'requestId': 'req-next',
          'decision': 'allow_session',
        },
        'id': recoveredFrame['id'],
      }),
    );

    final decoded = await recovered;
    expect(decoded.ok, isTrue);
    expect(decoded.requestId, 'req-next');
    expect(decoded.decision, 'allow_session');
  });
}
