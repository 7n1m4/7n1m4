// SPDX-License-Identifier: MIT

// Frontend-backend acp.prompt roundtrip with the real DaemonClient over an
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
  test('acpPrompt emits acp.prompt verb and decodes the reply', () async {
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
    final result = client.acpPrompt(
      command: 'opencode',
      prompt: 'Summarize this repo',
      args: const <String>['acp'],
      env: const <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      cwd: '/tmp/work',
      permissionPolicy: 'auto-read',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.prompt');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'Summarize this repo',
      'args': <String>['acp'],
      'env': <String, String>{'OPENCODE_CONFIG': '/tmp/oc.json'},
      'cwd': '/tmp/work',
      'permission_policy': 'auto-read',
    });
    expect(frame['id'], isA<int>());

    // Daemon acp.prompt success shape (gateway.rs acp.prompt handler).
    final data = <String, dynamic>{
      'sessionId': 'sess-42',
      'stopReason': 'end_turn',
      'finalText': 'Done: 3 files changed.',
      'updateCount': 2,
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': true,
        'data': data,
        'id': frame['id'],
      }),
    );

    expect(await result, data);
  });

  test('acpPrompt(sessionId:) sends session_id without command', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final sentBefore = fake.sent.length;
    final result = client.acpPrompt(
      sessionId: 'sess-42',
      prompt: 'Continue this session',
      permissionPolicy: 'auto-read',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.prompt');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-42',
      'prompt': 'Continue this session',
      'permission_policy': 'auto-read',
    });
    expect(
      (frame['payload'] as Map<String, dynamic>),
      isNot(contains('command')),
    );

    final data = <String, dynamic>{
      'sessionId': 'sess-42',
      'stopReason': 'end_turn',
      'finalText': 'continued',
      'updateCount': 1,
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': true,
        'data': data,
        'id': frame['id'],
      }),
    );
    expect(await result, data);
  });

  test('acpPrompt(sessionId:) wins over a supplied command', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpPrompt(
      sessionId: 'sess-42',
      command: 'opencode',
      prompt: 'next turn',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.prompt');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-42',
      'prompt': 'next turn',
      'permission_policy': 'auto-all',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': true,
        'data': <String, dynamic>{
          'sessionId': 'sess-42',
          'stopReason': 'end_turn',
          'finalText': 'ok',
          'updateCount': 1,
        },
        'id': frame['id'],
      }),
    );
    await result;
  });

  test('acpPrompt without sessionId or command fails closed locally', () async {
    final client = DaemonClient(
      transportFactory: () => ScriptedTransport(),
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    await expectLater(client.acpPrompt(prompt: 'hello'), throwsArgumentError);
    await expectLater(
      client.acpPrompt(sessionId: '', command: '', prompt: 'hello'),
      throwsArgumentError,
    );
  });

  test('Sequential prompts preserve session and scope policy', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    Future<Map<String, dynamic>> prompt({
      String? permissionPolicy,
    }) async {
      final pending = permissionPolicy == null
          ? client.acpPrompt(command: 'opencode', prompt: 'next')
          : client.acpPrompt(
              command: 'opencode',
              prompt: 'next',
              permissionPolicy: permissionPolicy,
            );
      await _pump();
      final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
      expect(frame['action'], 'acp.prompt');
      fake.receive(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'acp.prompt',
          'ok': true,
          'data': <String, dynamic>{
            'sessionId': 'sess-42',
            'stopReason': 'end_turn',
            'finalText': 'ok',
            'updateCount': 1,
          },
          'id': frame['id'],
        }),
      );
      return <String, dynamic>{
        'payload': frame['payload'],
        'result': await pending,
      };
    }

    final first = await prompt(permissionPolicy: 'auto-read');
    expect(
      (first['payload'] as Map<String, dynamic>)['permission_policy'],
      'auto-read',
    );
    expect((first['result'] as Map<String, dynamic>)['sessionId'], 'sess-42');

    final second = await prompt();
    final payload = second['payload'] as Map<String, dynamic>;
    // No policy supplied on the second call: the first call's policy does
    // not leak through; the wrapper's default applies instead.
    expect(payload['permission_policy'], 'auto-all');
    expect(
      (second['result'] as Map<String, dynamic>)['sessionId'],
      (first['result'] as Map<String, dynamic>)['sessionId'],
    );
  });

  test(
      'acpPrompt omits empty optionals, defaults permission_policy, '
      'and decodes a non-map reply to an empty map', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    // Edge: empty args / empty env / empty cwd -> omitted from payload;
    // permission_policy still defaults to 'auto-all'.
    final result = client.acpPrompt(
      command: 'opencode',
      prompt: 'hello',
      env: const <String, String>{},
      cwd: '',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.prompt');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'hello',
      'permission_policy': 'auto-all',
    });

    // No data object in the reply: wrapper falls back to an empty map.
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': true,
        'id': frame['id'],
      }),
    );

    expect(await result, <String, dynamic>{});
  });

  test('acpPrompt promotes an error reply', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpPrompt(command: 'opencode', prompt: 'hello');
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'acp.prompt');
    expect(frame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'hello',
      'permission_policy': 'auto-all',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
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

  test('acpPrompt recovers after a rejected prompt without stale data', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final rejected = client.acpPrompt(command: 'opencode', prompt: 'first');
    await _pump();
    final rejectedFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'rpc_invalid_request',
          'message': 'session not found',
        },
        'id': rejectedFrame['id'],
      }),
    );
    await expectLater(
      rejected,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.code, 'code', 'rpc_invalid_request')
            .having((e) => e.message, 'message', 'session not found'),
      ),
    );

    final recovered =
        client.acpPrompt(command: 'opencode', prompt: 'second');
    await _pump();
    final recoveredFrame =
        jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(recoveredFrame['action'], 'acp.prompt');
    expect(recoveredFrame['payload'], <String, dynamic>{
      'command': 'opencode',
      'prompt': 'second',
      'permission_policy': 'auto-all',
    });
    expect(recoveredFrame['id'], isNot(rejectedFrame['id']));

    final data = <String, dynamic>{
      'sessionId': 'sess-after-recovery',
      'stopReason': 'end_turn',
      'finalText': 'recovered answer',
      'updateCount': 1,
    };
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.prompt',
        'ok': true,
        'data': data,
        'id': recoveredFrame['id'],
      }),
    );
    expect(await recovered, data);
  });
}
