// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend gaming.ping roundtrip with the real DaemonClient over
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
      'action': 'gaming.ping',
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('gamingPing emits gaming.ping verb and decodes reachable + latency',
      () async {
    final (client, fake) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final result = client.gamingPing('192.0.2.10', 25565);
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'gaming.ping');
    expect(frame['payload'], <String, dynamic>{
      'host': '192.0.2.10',
      'port': 25565,
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'reachable': true,
      'latencyMs': 12,
    });

    final ping = await result;
    expect(ping.reachable, isTrue);
    expect(ping.latencyMs, 12);
  });

  test('gamingPing decodes unreachable reply with null latency', () async {
    final (client, fake) = await _connectedClient();
    final sentBefore = fake.sent.length;

    final result = client.gamingPing('192.0.2.99', 25565);
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'gaming.ping');
    expect(frame['payload'], <String, dynamic>{
      'host': '192.0.2.99',
      'port': 25565,
    });
    expect(frame['id'], isA<int>());

    _replyOk(fake, frame, <String, dynamic>{
      'reachable': false,
      'latencyMs': null,
    });

    final ping = await result;
    expect(ping.reachable, isFalse);
    expect(ping.latencyMs, isNull);
  });

  test('gamingPing throws protocol error on invalid latencyMs', () async {
    final (client, fake) = await _connectedClient();

    final result = client.gamingPing('192.0.2.10', 25565);
    await _pump();

    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having(
              (e) => e.kind,
              'kind',
              DaemonFailureKind.protocol,
            )
            .having(
              (e) => e.message,
              'message',
              'Invalid latencyMs in gaming.ping reply.',
            ),
      ),
    );
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    _replyOk(fake, frame, <String, dynamic>{
      'reachable': true,
      'latencyMs': 'fast',
    });
    await expectation;
  });
}
