// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend i18n.translate roundtrip with the real DaemonClient over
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

void main() {
  test('i18nTranslate emits i18n.translate verb and decodes the reply',
      () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    // Handshake: auth, then the core.status probe on connect.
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

    // Typed wrapper: capture the outgoing frame, then answer it.
    final sentBefore = fake.sent.length;
    final result = client.i18nTranslate(
      locale: 'ja',
      key: 'settings.title',
    );
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(frame['type'], 'rpc');
    expect(frame['action'], 'i18n.translate');
    expect(frame['payload'], <String, dynamic>{
      'locale': 'ja',
      'key': 'settings.title',
    });
    expect(frame['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'i18n.translate',
        'ok': true,
        'data': <String, dynamic>{'value': '設定'},
        'id': frame['id'],
      }),
    );

    expect(await result, '設定');
  });
}
