// SPDX-License-Identifier: GPL-3.0-or-later
//
// acp.list_sessions roundtrip: the typed wrapper emits the
// `acp.list_sessions` verb with {command, args, env} and decodes the
// daemon's `sessions` list into session maps. Empty list decodes to [].
// In-memory transport only; no socket and no daemon.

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

Future<DaemonClient> _connected(ScriptedTransport fake) async {
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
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
  return client;
}

void main() {
  test(
      'acpListSessions emits acp.list_sessions and decodes sessions reply',
      () async {
    final fake = ScriptedTransport();
    final client = await _connected(fake);
    addTearDown(client.dispose);

    final listing = client.acpListSessions(
      command: 'npx @zed-industries/claude-code-acp',
      args: const <String>['--stdio'],
      env: const <String, String>{'ACPQ': '1'},
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.list_sessions');
    expect(frame['payload'], <String, dynamic>{
      'command': 'npx @zed-industries/claude-code-acp',
      'args': <String>['--stdio'],
      'env': <String, String>{'ACPQ': '1'},
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_sessions',
        'ok': true,
        'data': <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{
              'sessionId': 'sess-1',
              'title': 'First',
              'cwd': '/tmp/work',
            },
            <String, dynamic>{
              'sessionId': 'sess-2',
              'title': 'Second',
              'cwd': '/tmp/other',
            },
          ],
        },
        'id': frame['id'],
      }),
    );

    expect(await listing, <Map<String, dynamic>>[
      <String, dynamic>{
        'sessionId': 'sess-1',
        'title': 'First',
        'cwd': '/tmp/work',
      },
      <String, dynamic>{
        'sessionId': 'sess-2',
        'title': 'Second',
        'cwd': '/tmp/other',
      },
    ]);
  });

  test('acpListSessions omits empty args/env and decodes empty list',
      () async {
    final fake = ScriptedTransport();
    final client = await _connected(fake);
    addTearDown(client.dispose);

    final listing = client.acpListSessions(command: 'agent-cmd');
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.list_sessions');
    expect(frame['payload'], <String, dynamic>{'command': 'agent-cmd'});

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_sessions',
        'ok': true,
        'data': <String, dynamic>{'sessions': <dynamic>[]},
        'id': frame['id'],
      }),
    );

    expect(await listing, isEmpty);
  });

  test(
      'acpListSessions recovers after rejection without stale sessions',
      () async {
    final fake = ScriptedTransport();
    final client = await _connected(fake);
    addTearDown(client.dispose);

    final first = client.acpListSessions(command: 'agent-cmd');
    await _pump();
    final firstFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(firstFrame['action'], 'acp.list_sessions');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_sessions',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'spawn_failed',
          'message': 'agent exited before initialize',
        },
        'id': firstFrame['id'],
      }),
    );
    await expectLater(
      first,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.code, 'code', 'spawn_failed'),
      ),
    );

    final second = client.acpListSessions(command: 'agent-retry');
    await _pump();
    final secondFrame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(secondFrame['action'], 'acp.list_sessions');
    expect(secondFrame['payload'], <String, dynamic>{
      'command': 'agent-retry',
    });
    expect(secondFrame['id'], isNot(firstFrame['id']));
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.list_sessions',
        'ok': true,
        'data': <String, dynamic>{
          'sessions': <Map<String, dynamic>>[
            <String, dynamic>{'sessionId': 'sess-recovered'},
          ],
        },
        'id': secondFrame['id'],
      }),
    );
    expect(await second, <Map<String, dynamic>>[
      <String, dynamic>{'sessionId': 'sess-recovered'},
    ]);
  });
}
