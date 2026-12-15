// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend mcp.tools_list roundtrip with the real DaemonClient over
// an in-memory ScriptedTransport. No socket, no daemon, no MCP server.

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
  return (fake, client);
}

void main() {
  test('mcpToolsList emits mcp.tools_list with stdio server and decodes tools',
      () async {
    final (fake, client) = await _connectedClient();

    final sentBefore = fake.sent.length;
    final result = client.mcpToolsList(
      command: 'uvx',
      args: const <String>['mcp-server-fetch'],
      env: const <String, String>{'FETCH_TIMEOUT': '30'},
      transport: 'stdio',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'mcp.tools_list');
    expect(frame['payload'], <String, dynamic>{
      'command': 'uvx',
      'args': <String>['mcp-server-fetch'],
      'env': <String, String>{'FETCH_TIMEOUT': '30'},
      'transport': 'stdio',
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.tools_list',
        'ok': true,
        'data': <String, dynamic>{
          'tools': <Map<String, dynamic>>[
            <String, dynamic>{
              'name': 'fetch',
              'description': 'Fetch a URL',
              'inputSchema': <String, dynamic>{
                'type': 'object',
                'properties': <String, dynamic>{
                  'url': <String, dynamic>{'type': 'string'},
                },
                'required': <String>['url'],
              },
            },
            <String, dynamic>{
              'name': 'health_check',
              'description': null,
              'inputSchema': <String, dynamic>{},
            },
          ],
        },
        'id': frame['id'],
      }),
    );

    expect(await result, <Map<String, dynamic>>[
      <String, dynamic>{
        'name': 'fetch',
        'description': 'Fetch a URL',
        'inputSchema': <String, dynamic>{
          'type': 'object',
          'properties': <String, dynamic>{
            'url': <String, dynamic>{'type': 'string'},
          },
          'required': <String>['url'],
        },
      },
      <String, dynamic>{
        'name': 'health_check',
        'description': null,
        'inputSchema': <String, dynamic>{},
      },
    ]);
  });

  test('mcpToolsList emits http server payload and decodes empty tools',
      () async {
    final (fake, client) = await _connectedClient();

    final sentBefore = fake.sent.length;
    final result = client.mcpToolsList(
      url: 'https://example.test/mcp',
      token: 'secret-token',
      transport: 'http',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'mcp.tools_list');
    // Omitted stdio fields (command/args/env) stay off the wire.
    expect(frame['payload'], <String, dynamic>{
      'url': 'https://example.test/mcp',
      'token': 'secret-token',
      'transport': 'http',
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.tools_list',
        'ok': true,
        'data': <String, dynamic>{
          'tools': <Map<String, dynamic>>[],
        },
        'id': frame['id'],
      }),
    );

    expect(await result, isEmpty);
  });

  test('mcpToolsList recovers after rejected reply with next typed result',
      () async {
    final (fake, client) = await _connectedClient();

    final rejected = client.mcpToolsList(command: 'bad-server');
    await _pump();
    final rejectedFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(rejectedFrame['action'], 'mcp.tools_list');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.tools_list',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'spawn_failed',
          'message': 'cannot start MCP server',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(
      rejected,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.code, 'code', 'spawn_failed')
            .having((e) => e.message, 'message', 'cannot start MCP server'),
      ),
    );

    final recovered = client.mcpToolsList(command: 'good-server');
    await _pump();
    final recoveredFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(recoveredFrame['action'], 'mcp.tools_list');
    expect(recoveredFrame['payload'], <String, dynamic>{
      'command': 'good-server',
    });
    expect(recoveredFrame['id'], isNot(rejectedFrame['id']));
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'mcp.tools_list',
        'ok': true,
        'data': <String, dynamic>{
          'tools': <Map<String, dynamic>>[
            <String, dynamic>{'name': 'recovered_tool'},
          ],
        },
        'id': recoveredFrame['id'],
      }),
    );
    expect(await recovered, <Map<String, dynamic>>[
      <String, dynamic>{'name': 'recovered_tool'},
    ]);
  });
}
