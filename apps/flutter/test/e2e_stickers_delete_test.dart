// SPDX-License-Identifier: GPL-3.0-or-later

// stickers.delete roundtrip: the typed wrapper emits the `stickers.delete`
// verb with the sticker id and decodes the daemon's `deleted` flag. A
// missing id decodes to false rather than throwing. In-memory transport
// only; no socket and no daemon.

import 'dart:async';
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

void main() {
  test('stickersDelete emits stickers.delete and decodes deleted reply', () async {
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

    final deleting = client.stickersDelete('sticker-1');
    final request = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(request['type'], 'rpc');
    expect(request['action'], 'stickers.delete');
    expect(request['payload'], <String, dynamic>{'id': 'sticker-1'});
    expect(request['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stickers.delete',
        'ok': true,
        'data': <String, dynamic>{'deleted': true},
        'id': request['id'],
      }),
    );
    expect(await deleting, isTrue);

    final missing = client.stickersDelete('sticker-missing');
    final missingRequest = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(missingRequest['action'], 'stickers.delete');
    expect(missingRequest['payload'], <String, dynamic>{
      'id': 'sticker-missing',
    });

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stickers.delete',
        'ok': true,
        'data': <String, dynamic>{'deleted': false},
        'id': missingRequest['id'],
      }),
    );
    expect(await missing, isFalse);
  });
}
