// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend acp.run roundtrip with the real DaemonClient over an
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
  test('acpRun emits acp.run verb and decodes the reply', () async {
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
    final result = client.acpRun(
      command: 'opencode',
      prompt: 'Summarize this repo',
      args: const <String>['acp'],
      env: const <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      cwd: '/tmp/work',
      permissionPolicy: 'auto-all',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.run');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'Summarize this repo',
      'args': <String>['acp'],
      'env': <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      'cwd': '/tmp/work',
      'permission_policy': 'auto-all',
    });
    expect(frame['id'], isA<int>());

    // Daemon acp.run success shape (gateway.rs acp.run handler).
    final data = <String, dynamic>{
      'sessionId': 'sess-42',
      'stopReason': 'end_turn',
      'finalText': 'Done: 3 files changed.',
      'updateCount': 1,
      'updates': <Map<String, dynamic>>[
        <String, dynamic>{'kind': 'agent_message_chunk', 'text': 'Working'},
      ],
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.run',
        'ok': true,
        'data': data,
        'id': frame['id'],
      }),
    );

    expect(await result, data);
  });

  test('acpRun omits empty optionals and promotes an error reply', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Edge: no args/env/cwd -> omitted from payload; permission_policy
    // still defaults to 'auto-all'. Error reply -> DaemonClientException.
    final result = client.acpRun(command: 'opencode', prompt: 'hello');
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.run');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'hello',
      'permission_policy': 'auto-all',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.run',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'spawn_failed',
          'message': 'agent exited before initialize',
        },
        'id': frame['id'],
      }),
    );

    await expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'spawn_failed')
            .having(
              (e) => e.message,
              'message',
              'agent exited before initialize',
            ),
      ),
    );
  });

  test('acpRun recovers after rejection without stale result on next call', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final rejected = client.acpRun(command: 'opencode', prompt: 'first attempt');
    await _pump();
    final rejectedFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(rejectedFrame['action'], 'acp.run');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.run',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'spawn_failed',
          'message': 'agent exited before initialize',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(
      rejected,
      throwsA(isA<DaemonClientException>().having((e) => e.code, 'code', 'spawn_failed')),
    );

    final recovered = client.acpRun(command: 'opencode', prompt: 'second attempt');
    await _pump();
    final recoveredFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(recoveredFrame['action'], 'acp.run');
    expect(recoveredFrame['id'], isNot(rejectedFrame['id']));
    expect(recoveredFrame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'second attempt',
      'permission_policy': 'auto-all',
    });

    final data = <String, dynamic>{
      'sessionId': 'sess-recovered',
      'stopReason': 'end_turn',
      'finalText': 'Recovered result.',
      'updateCount': 0,
      'updates': <Map<String, dynamic>>[],
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.run',
        'ok': true,
        'data': data,
        'id': recoveredFrame['id'],
      }),
    );

    expect(await recovered, data);
    expect(client.snapshot.state, DaemonConnectionState.connected);
  });
}
