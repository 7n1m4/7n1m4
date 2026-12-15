// SPDX-License-Identifier: MIT

// Frontend-backend ACP lifecycle roundtrips (load/resume/close/delete/
// set_mode/set_config_option) with the real DaemonClient over an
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

DaemonClient _client(ScriptedTransport fake) => DaemonClient(
  transportFactory: () => fake,
  authTimeout: const Duration(seconds: 2),
  rpcTimeout: const Duration(seconds: 2),
);

Map<String, dynamic> _lastFrame(ScriptedTransport fake) =>
    jsonDecode(fake.sent.last) as Map<String, dynamic>;

void _replyOk(
  ScriptedTransport fake,
  Map<String, dynamic> frame,
  String action,
  Map<String, dynamic> data,
) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': action,
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('acpLoadSession forwards cwd and decodes the setup reply', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final sentBefore = fake.sent.length;
    final result = client.acpLoadSession(
      sessionId: 'sess-9',
      cwd: '/tmp/work',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = _lastFrame(fake);
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'acp.load_session');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'cwd': '/tmp/work',
    });
    expect(frame['id'], isA<int>());

    final data = <String, dynamic>{
      'sessionId': 'sess-9',
      'updateCount': 2,
      'updates': <dynamic>[],
      'modes': <String, dynamic>{
        'currentModeId': 'default',
        'availableModes': <dynamic>[],
      },
      'configOptions': <dynamic>[],
    };
    _replyOk(fake, frame, 'acp.load_session', data);
    expect(await result, data);
  });

  test('acpLoadSession omits absent or empty cwd', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final absent = client.acpLoadSession(sessionId: 'sess-9');
    await _pump();
    var frame = _lastFrame(fake);
    expect(frame['action'], 'acp.load_session');
    expect(frame['payload'], <String, dynamic>{'session_id': 'sess-9'});
    _replyOk(fake, frame, 'acp.load_session', <String, dynamic>{
      'sessionId': 'sess-9',
      'updateCount': 0,
      'updates': <dynamic>[],
      'modes': null,
      'configOptions': <dynamic>[],
    });
    await absent;

    final empty = client.acpLoadSession(sessionId: 'sess-9', cwd: '');
    await _pump();
    frame = _lastFrame(fake);
    expect(frame['payload'], <String, dynamic>{'session_id': 'sess-9'});
    _replyOk(fake, frame, 'acp.load_session', <String, dynamic>{
      'sessionId': 'sess-9',
    });
    expect(await empty, <String, dynamic>{'sessionId': 'sess-9'});
  });

  test('acpResumeSession forwards cwd and decodes the setup reply', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpResumeSession(
      sessionId: 'sess-9',
      cwd: '/tmp/resumed',
    );
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.resume_session');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'cwd': '/tmp/resumed',
    });

    final data = <String, dynamic>{
      'sessionId': 'sess-9',
      'updateCount': 1,
      'updates': <dynamic>[],
      'modes': null,
      'configOptions': <dynamic>[],
    };
    _replyOk(fake, frame, 'acp.resume_session', data);
    expect(await result, data);
  });

  test('acpResumeSession omits cwd when absent', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpResumeSession(sessionId: 'sess-9');
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.resume_session');
    expect(frame['payload'], <String, dynamic>{'session_id': 'sess-9'});
    _replyOk(fake, frame, 'acp.resume_session', <String, dynamic>{
      'sessionId': 'sess-9',
    });
    expect(await result, <String, dynamic>{'sessionId': 'sess-9'});
  });

  test('acpCloseSession decodes an acknowledged close', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpCloseSession(sessionId: 'sess-9');
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.close_session');
    expect(frame['payload'], <String, dynamic>{'session_id': 'sess-9'});

    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': true,
      'refusal': null,
    };
    _replyOk(fake, frame, 'acp.close_session', data);
    expect(await result, data);
  });

  test('acpCloseSession surfaces a refusal reply unchanged', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpCloseSession(sessionId: 'sess-9');
    await _pump();

    final frame = _lastFrame(fake);
    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': false,
      'refusal': 'agent is busy',
    };
    _replyOk(fake, frame, 'acp.close_session', data);
    expect(await result, data);
  });

  test('acpDeleteSession decodes an acknowledged delete', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpDeleteSession(sessionId: 'sess-9');
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.delete_session');
    expect(frame['payload'], <String, dynamic>{'session_id': 'sess-9'});

    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': true,
      'refusal': null,
    };
    _replyOk(fake, frame, 'acp.delete_session', data);
    expect(await result, data);
  });

  test('acpDeleteSession surfaces a refusal reply unchanged', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpDeleteSession(sessionId: 'sess-9');
    await _pump();

    final frame = _lastFrame(fake);
    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'acknowledged': false,
      'refusal': 'session is pinned',
    };
    _replyOk(fake, frame, 'acp.delete_session', data);
    expect(await result, data);
  });

  test('acpSetMode sends session and mode ids and decodes the reply',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpSetMode(
      sessionId: 'sess-9',
      modeId: 'plan',
    );
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.set_mode');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'mode_id': 'plan',
    });

    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'modeId': 'plan',
    };
    _replyOk(fake, frame, 'acp.set_mode', data);
    expect(await result, data);
  });

  test('acpSetConfigOption forwards a string value verbatim', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpSetConfigOption(
      sessionId: 'sess-9',
      configId: 'model',
      value: 'gpt-x',
    );
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.set_config_option');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'config_id': 'model',
      'value': 'gpt-x',
    });

    final data = <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'configId': 'model',
      'configOptions': <dynamic>[],
    };
    _replyOk(fake, frame, 'acp.set_config_option', data);
    expect(await result, data);
  });

  test('acpSetConfigOption forwards a boolean value verbatim', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpSetConfigOption(
      sessionId: 'sess-9',
      configId: 'telemetry',
      value: true,
    );
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.set_config_option');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'config_id': 'telemetry',
      'value': true,
    });

    _replyOk(fake, frame, 'acp.set_config_option', <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'configId': 'telemetry',
      'configOptions': <dynamic>[],
    });
    expect(await result, containsPair('configId', 'telemetry'));
  });

  test('acpSetConfigOption forwards a map value verbatim', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final typed = <String, dynamic>{'type': 'boolean', 'value': false};
    final result = client.acpSetConfigOption(
      sessionId: 'sess-9',
      configId: 'telemetry',
      value: typed,
    );
    await _pump();

    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.set_config_option');
    expect(frame['payload'], <String, dynamic>{
      'session_id': 'sess-9',
      'config_id': 'telemetry',
      'value': typed,
    });

    _replyOk(fake, frame, 'acp.set_config_option', <String, dynamic>{
      'ok': true,
      'sessionId': 'sess-9',
      'configId': 'telemetry',
      'configOptions': <dynamic>[],
    });
    expect(await result, containsPair('configId', 'telemetry'));
  });

  test('lifecycle error replies promote to DaemonClientException', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.acpCloseSession(sessionId: 'missing');
    await _pump();
    final frame = _lastFrame(fake);
    expect(frame['action'], 'acp.close_session');

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'acp.close_session',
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
            .having((e) => e.message, 'message', 'no such ACP session'),
      ),
    );
  });
}
