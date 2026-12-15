// SPDX-License-Identifier: GPL-3.0-or-later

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

Map<String, dynamic> _requestFor(ScriptedTransport transport, String action) {
  for (final frame in transport.sent.reversed) {
    final decoded = jsonDecode(frame) as Map<String, dynamic>;
    if (decoded['action'] == action) return decoded;
  }
  fail('no $action request reached the wire');
}

Future<(ScriptedTransport, DaemonClient)> _connectedClient() async {
  final transport = ScriptedTransport();
  final client = DaemonClient(
    transportFactory: () => transport,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  final connecting = client.connect(const ConnectionSettings(authToken: 'tok'));
  await _pump();
  transport.receive('{"type":"auth","ok":true}');
  await _pump();
  final probe = jsonDecode(transport.sent[1]) as Map<String, dynamic>;
  transport.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'core.status',
      'ok': true,
      'data': _healthyCore,
      'id': probe['id'],
    }),
  );
  await connecting;

  // Drain event.subscribe.
  final subscribeIds = <Object?>[];
  for (final frame in transport.sent) {
    final decoded = jsonDecode(frame) as Map<String, dynamic>;
    if (decoded['action'] == 'event.subscribe') {
      subscribeIds.add(decoded['id']);
    }
  }
  for (final id in subscribeIds) {
    transport.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'event.subscribe',
        'ok': true,
        'data': <String, dynamic>{'ok': true},
        'id': id,
      }),
    );
  }
  await _pump();
  return (transport, client);
}

void main() {
  test('event_log.clear roundtrip emits verb and decodes ok reply', () async {
    final (transport, client) = await _connectedClient();
    addTearDown(client.dispose);

    final clearing = client.eventLogClear();
    await _pump();

    final request = _requestFor(transport, 'event_log.clear');
    expect(request['type'], 'rpc');
    expect(request['action'], 'event_log.clear');
    expect(request['id'], isA<int>());

    final replyFrame = jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'event_log.clear',
      'ok': true,
      'data': <String, dynamic>{'ok': true},
      'id': request['id'],
    });
    final parsed = ServerFrame.parse(replyFrame);
    expect(parsed.parseError, isNull);
    expect(parsed.kind, ServerFrameKind.rpc);
    expect(parsed.reply, isNotNull);
    expect(parsed.reply!.action, 'event_log.clear');
    expect(parsed.reply!.ok, isTrue);
    expect(parsed.reply!.data, <String, dynamic>{'ok': true});

    transport.receive(replyFrame);

    expect(await clearing, isTrue);
  });

  test(
    'event_log.clear malformed non-bool inner ok raises protocol failure',
    () async {
      final (transport, client) = await _connectedClient();
      addTearDown(client.dispose);

      final clearing = client.eventLogClear();
      await _pump();
      final request = _requestFor(transport, 'event_log.clear');
      transport.receive(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'event_log.clear',
          'ok': true,
          'data': <String, dynamic>{'ok': 'yes'},
          'id': request['id'],
        }),
      );
      await expectLater(
        clearing,
        throwsA(
          isA<DaemonClientException>()
              .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
              .having(
                (e) => e.message,
                'message',
                contains('Invalid event_log.clear reply.'),
              ),
        ),
      );
    },
  );
}
