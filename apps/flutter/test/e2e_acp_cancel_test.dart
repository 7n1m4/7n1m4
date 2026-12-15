// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend acp.cancel roundtrip with the real DaemonClient over an
// in-memory ScriptedTransport. No socket, no daemon, no device.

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
  test('acpCancel emits acp.cancel verb and decodes the ack', () async {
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
    final result = client.acpCancel(
      sessionId: 'sess-42',
      command: 'opencode',
      args: const <String>['acp'],
      env: const <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      cwd: '/tmp/work',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.cancel');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-42',
      'command': 'opencode',
      'args': <String>['acp'],
      'env': <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      'cwd': '/tmp/work',
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': true,
        'data': <String, dynamic>{'ok': true},
        'id': frame['id'],
      }),
    );

    expect(await result, isTrue);
  });

  test('acpCancel omits empty optionals and decodes a negative ack',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Edge: empty command/args/env/cwd -> omitted, only session_id sent.
    // A successful rpc reply whose data.ok is false decodes to false.
    final result = client.acpCancel(
      sessionId: 'sess-42',
      command: '',
      args: const <String>[],
      env: const <String, String>{},
      cwd: '',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.cancel');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-42',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': true,
        'data': <String, dynamic>{'ok': false},
        'id': frame['id'],
      }),
    );

    expect(await result, isFalse);
  });

  test('acpCancel falls back to rpc ok without data and promotes an error',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    // No data object in the reply: ack comes from the rpc-level ok flag.
    final ack = client.acpCancel(sessionId: 'sess-42');
    await _pump();
    final ackFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': true,
        'id': ackFrame['id'],
      }),
    );
    expect(await ack, isTrue);

    // Error reply -> DaemonClientException via _callOk.
    final result = client.acpCancel(sessionId: 'sess-42');
    await _pump();
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.cancel');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-42',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'session_not_found',
          'message': 'no such ACP session',
        },
        'id': frame['id'],
      }),
    );

    await expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'session_not_found')
            .having(
              (e) => e.message,
              'message',
              'no such ACP session',
            ),
      ),
    );
  });

  test('concurrent acpCancel calls route reversed replies by request id',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final first = client.acpCancel(sessionId: 'sess-first');
    final second = client.acpCancel(sessionId: 'sess-second');
    await _pump();

    final firstFrame =
        jsonDecode(fake.sent[fake.sent.length - 2]) as Map<String, dynamic>;
    final secondFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(firstFrame['action'], 'acp.cancel');
    expect(secondFrame['action'], 'acp.cancel');
    expect(firstFrame['payload'], <String, dynamic>{
      'session_id': 'sess-first',
    });
    expect(secondFrame['payload'], <String, dynamic>{
      'session_id': 'sess-second',
    });
    expect(firstFrame['id'], isNot(secondFrame['id']));

    // Reply to the second caller first, with opposite outcomes.
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': true,
        'data': <String, dynamic>{'ok': false},
        'id': secondFrame['id'],
      }),
    );
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.cancel',
        'ok': true,
        'data': <String, dynamic>{'ok': true},
        'id': firstFrame['id'],
      }),
    );

    expect(await first, isTrue);
    expect(await second, isFalse);
  });
}
