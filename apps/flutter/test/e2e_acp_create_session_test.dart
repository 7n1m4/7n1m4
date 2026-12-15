// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend acp.create_session roundtrip with the real DaemonClient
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

void main() {
  test('acpCreateSession emits acp.create_session verb and decodes the reply',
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
    final result = client.acpCreateSession(
      command: 'opencode',
      args: const <String>['acp'],
      env: const <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      cwd: '/tmp/work',
      permissionPolicy: 'auto-all',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.create_session');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'args': <String>['acp'],
      'env': <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      'cwd': '/tmp/work',
      'permission_policy': 'auto-all',
    });
    expect(frame['id'], isA<int>());

    // Daemon reply shape (gateway.rs acp.create_session handler).
    final data = <String, dynamic>{
      'sessionId': 'sess-42',
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.create_session',
        'ok': true,
        'data': data,
        'id': frame['id'],
      }),
    );

    expect(await result, data);
  });

  test('acpCreateSession omits empty optionals and promotes an error reply',
      () async {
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
    final result = client.acpCreateSession(command: 'opencode');
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.create_session');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'permission_policy': 'auto-all',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.create_session',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'missing_command',
          'message': 'missing command',
        },
        'id': frame['id'],
      }),
    );

    await expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'missing_command')
            .having((e) => e.message, 'message', 'missing command'),
      ),
    );
  });

  test(
      'acpCreateSession recovers after a rejected call with no stale result',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final rejected = client.acpCreateSession(command: 'bad-agent');
    await _pump();
    final rejectedFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(rejectedFrame['action'], 'acp.create_session');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.create_session',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'spawn_failed',
          'message': 'spawn failed',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(
      rejected,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.code, 'code', 'spawn_failed'),
      ),
    );

    final recovered = client.acpCreateSession(
      command: 'opencode',
      cwd: '/tmp/recovered',
      permissionPolicy: 'ask-first',
    );
    await _pump();
    final recoveredFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(recoveredFrame['action'], 'acp.create_session');
    expect(recoveredFrame['id'], isNot(rejectedFrame['id']));
    expect(recoveredFrame['payload'], <String, dynamic>{
      'command': 'opencode',
      'cwd': '/tmp/recovered',
      'permission_policy': 'ask-first',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.create_session',
        'ok': true,
        'data': <String, dynamic>{'sessionId': 'sess-recovered'},
        'id': recoveredFrame['id'],
      }),
    );
    final data = await recovered;
    expect(data, <String, dynamic>{'sessionId': 'sess-recovered'});
  });
}
