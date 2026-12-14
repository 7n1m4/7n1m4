// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend cards.export roundtrip with the real DaemonClient over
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
}

DaemonClient _client(ScriptedTransport fake) {
  final client = DaemonClient(
    transportFactory: () => fake,
    authTimeout: const Duration(seconds: 2),
    rpcTimeout: const Duration(seconds: 2),
  );
  addTearDown(client.dispose);
  return client;
}

Map<String, dynamic> _requestFrame(ScriptedTransport fake) =>
    jsonDecode(fake.sent.last) as Map<String, dynamic>;

void _expectExportFrame(Map<String, dynamic> frame, String id) {
  expect(frame['type'], 'rpc');
  expect(frame['action'], 'cards.export');
  expect(frame['payload'], <String, dynamic>{'id': id});
  expect(frame['id'], isA<int>());
}

void _replyOk(ScriptedTransport fake, Object? id, Object? data) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'cards.export',
      'ok': true,
      'data': data,
      'id': id,
    }),
  );
}

void main() {
  test('cardsExport emits cards.export verb and returns json verbatim',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final sentBefore = fake.sent.length;
    final result = client.cardsExport('card-1');
    await _pump();

    expect(fake.sent, hasLength(sentBefore + 1));
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-1');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'json': '{"name":"Miso"}',
      'card': <String, dynamic>{'name': 'ignored'},
      'pngBase64': 'ignored',
    });

    expect(await result, '{"name":"Miso"}');
  });

  test('cardsExport encodes card map when json is absent or not a string',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final card = <String, dynamic>{
      'name': 'Miso',
      'version': '2.0',
      'tags': <String>['cat', 'companion'],
    };
    final result = client.cardsExport('card-2');
    await _pump();
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-2');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'json': 42,
      'card': card,
      'pngBase64': 'ignored',
    });

    final exported = await result;
    expect(jsonDecode(exported), card);
  });

  test('cardsExport fallback preserves multiline Unicode text exactly',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    const text = '雪\ncafé';
    final result = client.cardsExport('card-unicode');
    await _pump();
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-unicode');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'json': null,
      'card': <String, dynamic>{'description': text},
    });

    final exported = jsonDecode(await result) as Map<String, dynamic>;
    expect(exported['description'], text);
  });

  test('cardsExport returns pngBase64 when json and card are unusable',
      () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final result = client.cardsExport('card-3');
    await _pump();
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-3');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'json': <String, dynamic>{'not': 'a string'},
      'card': 'not-a-map',
      'pngBase64': 'iVBORw0KGgo=',
    });

    expect(await result, 'iVBORw0KGgo=');
  });

  test('cardsExport rejects a reply with no usable export field', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final result = client.cardsExport('card-4');
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.protocol)
            .having(
              (e) => e.message,
              'message',
              'Invalid cards.export reply.',
            ),
      ),
    );
    await _pump();
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-4');

    _replyOk(fake, frame['id'], <String, dynamic>{
      'json': 42,
      'card': <String>['not', 'a', 'map'],
      'pngBase64': 42,
    });

    await expectation;
  });

  test('cardsExport rejects non-map reply data', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final result = client.cardsExport('card-5');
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
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-5');

    _replyOk(fake, frame['id'], 'not-a-map');

    await expectation;
  });

  test('cardsExport propagates an rpc error reply', () async {
    final fake = ScriptedTransport();
    final client = _client(fake);
    await _connect(client, fake);

    final result = client.cardsExport('card-6');
    final expectation = expectLater(
      result,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.rpc)
            .having((e) => e.code, 'code', 'not_found')
            .having((e) => e.message, 'message', 'no such card'),
      ),
    );
    await _pump();
    final frame = _requestFrame(fake);
    _expectExportFrame(frame, 'card-6');

    fake.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'cards.export',
        'ok': false,
        'error': <String, dynamic>{
          'code': 'not_found',
          'message': 'no such card',
        },
        'id': frame['id'],
      }),
    );

    await expectation;
  });
}
