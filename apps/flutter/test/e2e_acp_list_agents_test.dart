// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend acp.list_agents roundtrip with the real DaemonClient over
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

Future<(ScriptedTransport, DaemonClient)> _connectedClient() async {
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
  return (fake, client);
}

void main() {
  test('acpListAgents emits acp.list_agents verb and decodes agents reply',
      () async {
    final (fake, client) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final listing = client.acpListAgents();
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.list_agents');
    expect(frame.containsKey('payload'), isFalse);
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_agents',
        'ok': true,
        'data': <String, dynamic>{
          'agents': <dynamic>[
            <String, dynamic>{
              'name': 'codex',
              'state': 'stopped',
              'command': 'codex',
              'args': <String>['--port=8080'],
              'pid': null,
              'enabled': false,
              'permissionPolicy': 'auto-read',
              'cwd': '/tmp/work',
            },
            <String, dynamic>{
              'name': 'claude',
              'state': 'stopped',
              'command': 'claude',
              'args': <String>[],
              'pid': null,
              'enabled': true,
              'permissionPolicy': 'prompt',
            },
            // Non-map row: _objects skips it instead of failing the decode.
            'not-a-map',
          ],
        },
        'id': frame['id'],
      }),
    );

    expect(await listing, <Map<String, dynamic>>[
      <String, dynamic>{
        'name': 'codex',
        'state': 'stopped',
        'command': 'codex',
        'args': <String>['--port=8080'],
        'pid': null,
        'enabled': false,
        'permissionPolicy': 'auto-read',
        'cwd': '/tmp/work',
      },
      <String, dynamic>{
        'name': 'claude',
        'state': 'stopped',
        'command': 'claude',
        'args': <String>[],
        'pid': null,
        'enabled': true,
        'permissionPolicy': 'prompt',
      },
    ]);
  });

  test('acpListAgents decodes the empty-registry reply as an empty list',
      () async {
    final (fake, client) = await _connectedClient();

    final listing = client.acpListAgents();
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.list_agents');
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_agents',
        'ok': true,
        'data': <String, dynamic>{'agents': <dynamic>[]},
        'id': frame['id'],
      }),
    );

    expect(await listing, isEmpty);
  });

  test('acpListAgents recovers after a rejected reply with fresh agents',
      () async {
    final (fake, client) = await _connectedClient();

    final rejected = client.acpListAgents();
    // Attach the error expectation before replying so the rejection is not
    // reported as unhandled.
    final rejection = expectLater(
      rejected,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.rpc,
        ),
      ),
    );
    await _pump();
    final rejectFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(rejectFrame['action'], 'acp.list_agents');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_agents',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'rpc_error',
          'message': 'registry unavailable',
        },
        'id': rejectFrame['id'],
      }),
    );
    await rejection;

    final listing = client.acpListAgents();
    await _pump();
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.list_agents');
    expect(frame['id'], isNot(rejectFrame['id']));
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_agents',
        'ok': true,
        'data': <String, dynamic>{
          'agents': <dynamic>[
            <String, dynamic>{
              'name': 'recovered-agent',
              'state': 'stopped',
              'command': 'recovered',
              'enabled': true,
            },
          ],
        },
        'id': frame['id'],
      }),
    );

    expect(await listing, <Map<String, dynamic>>[
      <String, dynamic>{
        'name': 'recovered-agent',
        'state': 'stopped',
        'command': 'recovered',
        'enabled': true,
      },
    ]);
  });
}
