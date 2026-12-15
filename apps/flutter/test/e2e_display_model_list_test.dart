// SPDX-License-Identifier: GPL-3.0-or-later

// display-model.list roundtrip: the typed wrapper emits the
// `display-model.list` verb and decodes the daemon's `models` catalog into
// DisplayModelDescriptor rows. Malformed rows are skipped by the wrapper.
// In-memory transport only; no socket and no daemon.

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

Future<(DaemonClient, ScriptedTransport)> _connectedClient() async {
  final fake = ScriptedTransport();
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
  return (client, fake);
}

void main() {
  test(
      'displayModelList emits display-model.list and decodes models reply',
      () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final listing = client.displayModelList();
    final request = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(request['type'], 'rpc');
    expect(request['action'], 'display-model.list');
    expect(request.containsKey('payload'), isFalse);
    expect(request['id'], isA<int>());

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'display-model.list',
        'ok': true,
        'data': <String, dynamic>{
          'models': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'model-1',
              'name': 'Alpha',
              'format': 'vrm',
              'source': 'preset',
              'file': 'alpha.vrm',
              'url': 'https://example.invalid/alpha.vrm',
            },
            <String, dynamic>{
              'id': 'model-2',
              'name': 'Beta',
              'format': 'live2d',
              'source': 'daemon',
              'file': 'beta.model3.json',
              'url': 'https://example.invalid/beta',
            },
            // Malformed row (missing url): wrapper must skip, not fail.
            <String, dynamic>{
              'id': 'broken',
              'name': 'Broken',
              'format': 'vrm',
              'source': 'preset',
              'file': 'broken.vrm',
            },
          ],
        },
        'id': request['id'],
      }),
    );

    final models = await listing;
    expect(models, hasLength(2));
    expect(models[0].id, 'model-1');
    expect(models[0].name, 'Alpha');
    expect(models[0].format, 'vrm');
    expect(models[0].source, 'preset');
    expect(models[0].file, 'alpha.vrm');
    expect(models[0].url, 'https://example.invalid/alpha.vrm');
    expect(models[1].id, 'model-2');
    expect(models[1].name, 'Beta');
    expect(models[1].format, 'live2d');
    expect(models[1].source, 'daemon');
    expect(models[1].file, 'beta.model3.json');
    expect(models[1].url, 'https://example.invalid/beta');
  });

  test(
      'displayModelList fails closed when success reply omits models array',
      () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final listing = client.displayModelList();
    final request = jsonDecode(fake.sent.last) as Map<String, dynamic>;
    expect(request['action'], 'display-model.list');
    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'display-model.list',
        'ok': true,
        'data': <String, dynamic>{},
        'id': request['id'],
      }),
    );

    await expectLater(
      listing,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
  });
}
