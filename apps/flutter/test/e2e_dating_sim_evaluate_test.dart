// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend dating_sim.evaluate roundtrip with the real DaemonClient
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

Future<(DaemonClient, ScriptedTransport)> _connectedClient() async {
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
  return (client, fake);
}

void _replyOk(ScriptedTransport fake, Map<String, dynamic> frame, Object? data) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'dating_sim.evaluate',
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('datingSimEvaluate sends map input verbatim and decodes reply data',
      () async {
    final (client, fake) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final input = <String, dynamic>{
      'choice': 'accept',
      'mood': 0.7,
      'nested': <String, dynamic>{'turn': 3},
    };
    final result = client.datingSimEvaluate(input);
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'dating_sim.evaluate');
    expect(frame['payload'], input);
    expect(frame['id'], isA<int>());

    final data = <String, dynamic>{
      'ok': true,
      'score': 42,
      'nextScene': 'By the window.',
      'nested': <String, dynamic>{
        'tags': <String>['x', 'y'],
      },
    };
    _replyOk(fake, frame, data);

    expect(await result, data);
  });

  test('datingSimEvaluate wraps non-map input under input key', () async {
    final (client, fake) = await _connectedClient();

    final result = client.datingSimEvaluate('hello');
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'dating_sim.evaluate');
    expect(frame['payload'], <String, dynamic>{'input': 'hello'});

    _replyOk(fake, frame, <String, dynamic>{'evaluated': true});
    expect(await result, <String, dynamic>{'evaluated': true});
  });

  test('datingSimEvaluate decodes non-map reply data to empty map', () async {
    final (client, fake) = await _connectedClient();

    final result = client.datingSimEvaluate(<String, dynamic>{'choice': 'x'});
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    _replyOk(fake, frame, <String>['not', 'a', 'map']);

    expect(await result, isEmpty);
    expect(await result, <String, dynamic>{});
  });

  test('datingSimEvaluate promotes rpc error reply to DaemonClientException',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.datingSimEvaluate(<String, dynamic>{'choice': 'x'});
    await _pump();

    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having(
              (e) => e.kind,
              'kind',
              DaemonFailureKind.rpc,
            )
            .having((e) => e.code, 'code', 'invalid_request')
            .having((e) => e.message, 'message', 'bad input'),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'dating_sim.evaluate',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'invalid_request',
          'message': 'bad input',
        },
        'id': frame['id'],
      }),
    );
    await expectation;
  });

  test('datingSimEvaluate rpc failure without error uses default message',
      () async {
    final (client, fake) = await _connectedClient();

    final result = client.datingSimEvaluate(<String, dynamic>{'choice': 'x'});
    await _pump();

    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', isNull)
            .having(
              (e) => e.message,
              'message',
              'dating_sim.evaluate failed.',
            ),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'dating_sim.evaluate',
        'ok': false,
        'id': frame['id'],
      }),
    );
    await expectation;
  });
}
