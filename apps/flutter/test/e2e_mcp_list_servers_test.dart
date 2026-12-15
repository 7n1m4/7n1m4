// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend mcp.list_servers roundtrip with the real DaemonClient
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

Future<({DaemonClient client, ScriptedTransport fake})> _connected() async {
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
  return (client: client, fake: fake);
}

void main() {
  test('mcpListServers emits mcp.list_servers verb and decodes the reply',
      () async {
    final (:client, :fake) = await _connected();

    final servers = <Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'fs',
        'name': 'filesystem',
        'transport': 'stdio',
        'command': 'npx',
      },
      <String, dynamic>{
        'id': 'gh',
        'name': 'github',
        'transport': 'http',
        'url': 'https://example.invalid/mcp',
      },
    ];

    final sentBefore = fake.sent.length;
    final result = client.mcpListServers(
      query: 'file',
      baseUrl: 'http://127.0.0.1:6121',
      limit: 5,
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'mcp.list_servers');
    expect(frame['payload'], <String, dynamic>{
      'query': 'file',
      'base_url': 'http://127.0.0.1:6121',
      'limit': 5,
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.list_servers',
        'ok': true,
        'data': <String, dynamic>{'servers': servers},
        'id': frame['id'],
      }),
    );

    expect(await result, servers);
  });

  test('mcpListServers decodes an empty servers list', () async {
    final (:client, :fake) = await _connected();

    final sentBefore = fake.sent.length;
    final result = client.mcpListServers();
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'mcp.list_servers');
    // Optional query/base_url are omitted; only the default limit is sent.
    expect(frame['payload'], <String, dynamic>{'limit': 50});
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.list_servers',
        'ok': true,
        'data': <String, dynamic>{'servers': <dynamic>[]},
        'id': frame['id'],
      }),
    );

    expect(await result, isEmpty);
  });

  test('mcpListServers recovers after rejected reply with fresh servers',
      () async {
    final (:client, :fake) = await _connected();

    final rejected = client.mcpListServers(query: 'file');
    await _pump();
    final rejectedFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(rejectedFrame['action'], 'mcp.list_servers');
    expect(rejectedFrame['payload'], <String, dynamic>{
      'query': 'file',
      'limit': 50,
    });
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.list_servers',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'mcp_registry_unavailable',
          'message': 'registry offline',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(
      rejected,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'mcp_registry_unavailable')
            .having((e) => e.message, 'message', 'registry offline'),
      ),
    );

    final recoveredServers = <Map<String, dynamic>>[
      <String, dynamic>{'id': 'fs', 'name': 'filesystem'},
    ];
    final recovered = client.mcpListServers();
    await _pump();
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'mcp.list_servers');
    expect(frame['payload'], <String, dynamic>{'limit': 50});
    expect(frame['id'], isNot(rejectedFrame['id']));
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.list_servers',
        'ok': true,
        'data': <String, dynamic>{'servers': recoveredServers},
        'id': frame['id'],
      }),
    );
    expect(await recovered, recoveredServers);
  });
}
