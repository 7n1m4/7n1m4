// SPDX-License-Identifier: GPL-3.0-or-later

// stickers.put roundtrip: the typed wrapper emits the `stickers.put` verb
// with {id, name, dataB64} and decodes the daemon's nested `sticker` row
// into a StickerInfo. In-memory transport only; no socket and no daemon.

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

Future<({ScriptedTransport fake, DaemonClient client})> _connected() async {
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
  return (fake: fake, client: client);
}

void main() {
  test('stickersPut emits stickers.put and decodes StickerInfo reply', () async {
    final (:fake, :client) = await _connected();

    final putting = client.stickersPut(
      id: 'sticker-1',
      name: 'Wave',
      dataB64: 'aGVsbG8=',
    );
    final request = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(request['type'], 'rpc');
    expect(request['action'], 'stickers.put');
    expect(request['payload'], <String, dynamic>{
      'id': 'sticker-1',
      'name': 'Wave',
      'dataB64': 'aGVsbG8=',
    });
    expect(request['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stickers.put',
        'ok': true,
        'data': <String, dynamic>{
          'sticker': <String, dynamic>{
            'id': 'sticker-1',
            'name': 'Wave',
            'size': 5,
            'createdAt': 1700000000000,
            'updatedAt': 1700000001000,
          },
        },
        'id': request['id'],
      }),
    );

    final info = await putting;
    expect(info.id, 'sticker-1');
    expect(info.name, 'Wave');
    expect(info.size, 5);
    expect(info.createdAt, 1700000000000);
    expect(info.updatedAt, 1700000001000);
  });

  test('stickersPut rejects reply with missing size', () async {
    final (:fake, :client) = await _connected();

    final putting = client.stickersPut(
      id: 'sticker-1',
      name: 'Wave',
      dataB64: 'aGVsbG8=',
    );
    final request = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(request['action'], 'stickers.put');

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'stickers.put',
        'ok': true,
        'data': <String, dynamic>{
          'sticker': <String, dynamic>{
            'id': 'sticker-1',
            'name': 'Wave',
            'createdAt': 1700000000000,
            'updatedAt': 1700000001000,
          },
        },
        'id': request['id'],
      }),
    );

    await expectLater(
      putting,
      throwsA(isA<DaemonClientException>().having(
        (e) => e.kind,
        'kind',
        DaemonFailureKind.protocol,
      )),
    );
  });
}
