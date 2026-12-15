// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend event_log.append roundtrip with the real DaemonClient over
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

Future<void> _connect(DaemonClient client, ScriptedTransport fake) async {
  final connecting =
      client.connect(const ConnectionSettings(authToken: 'tok'));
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
}

void main() {
  test('eventLogAppend emits event_log.append verb and decodes the reply',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final stored = <String, dynamic>{
      'id': 'evt-42',
      'timestamp': 1700000000000,
      'isoTime': '2023-11-14T22:13:20.000Z',
      'category': 'proactivity',
      'type': 'heartbeat',
      'source': 'heartbeat',
      'textSummary': 'User idle for 10 minutes',
      'autonomous': true,
      'payload': <String, dynamic>{'idleMinutes': 10},
      'inspectable': true,
    };

    final sentBefore = fake.sent.length;
    final result = client.eventLogAppend(
      category: 'proactivity',
      type: 'heartbeat',
      source: 'heartbeat',
      textSummary: 'User idle for 10 minutes',
      autonomous: true,
      payload: const <String, dynamic>{'idleMinutes': 10},
      inspectable: true,
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'event_log.append');
    expect(frame['payload'], <String, dynamic>{
      'category': 'proactivity',
      'type': 'heartbeat',
      'source': 'heartbeat',
      'textSummary': 'User idle for 10 minutes',
      'autonomous': true,
      'payload': <String, dynamic>{'idleMinutes': 10},
      'inspectable': true,
    });
    expect(frame['id'], isA<int>());

    final replyFrame = jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'event_log.append',
      'ok': true,
      'data': stored,
      'id': frame['id'],
    });
    final parsed = ServerFrame.parse(replyFrame);
    expect(parsed.parseError, isNull);
    expect(parsed.kind, ServerFrameKind.rpc);
    expect(parsed.reply, isNotNull);
    expect(parsed.reply!.action, 'event_log.append');
    expect(parsed.reply!.ok, isTrue);
    expect(parsed.reply!.data, stored);

    fake.receive(replyFrame);

    expect(await result, stored);
  });

  test('eventLogAppend omits null optionals from the payload', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.eventLogAppend(
      category: 'chat',
      type: 'message',
      source: 'chat',
      textSummary: 'User sent a message',
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'event_log.append');
    expect(frame['payload'], <String, dynamic>{
      'category': 'chat',
      'type': 'message',
      'source': 'chat',
      'textSummary': 'User sent a message',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event_log.append',
        'ok': true,
        'data': <String, dynamic>{'id': 'evt-43'},
        'id': frame['id'],
      }),
    );

    expect(await result, <String, dynamic>{'id': 'evt-43'});
  });

  test('eventLogAppend rejects a reply whose data is not a map', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.eventLogAppend(
      category: 'chat',
      type: 'message',
      source: 'chat',
      textSummary: 'User sent a message',
    );
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
    await _pump();

    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'event_log.append');

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event_log.append',
        'ok': true,
        'data': 'not-a-map',
        'id': frame['id'],
      }),
    );

    await expectation;
  });

  test('eventLogAppend preserves explicitly false optionals', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);
    await _connect(client, fake);

    final result = client.eventLogAppend(
      category: 'chat',
      type: 'message',
      source: 'chat',
      textSummary: 'User sent a message',
      autonomous: false,
      inspectable: false,
    );
    await _pump();
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['action'], 'event_log.append');
    expect(frame['payload'], <String, dynamic>{
      'category': 'chat',
      'type': 'message',
      'source': 'chat',
      'textSummary': 'User sent a message',
      'autonomous': false,
      'inspectable': false,
    });
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event_log.append',
        'ok': true,
        'data': <String, dynamic>{'id': 'evt-44'},
        'id': frame['id'],
      }),
    );
    expect(await result, <String, dynamic>{'id': 'evt-44'});
  });
}
