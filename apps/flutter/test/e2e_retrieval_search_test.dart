// SPDX-License-Identifier: GPL-3.0-or-later

// Frontend-backend retrieval.search roundtrip with the real DaemonClient over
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

Future<DaemonClient> _connect(ScriptedTransport fake) async {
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
  return client;
}

Future<Map<String, dynamic>> _expectSearchFrame(
  ScriptedTransport fake,
  int sentBefore, {
  required String query,
  required int limit,
}) async {
  await _pump();
  expect(fake.sent, hasLength(sentBefore + 1));
  final frame = jsonDecode(fake.sent.last) as Map<String, dynamic>;
  expect(frame['type'], 'rpc');
  expect(frame['action'], 'retrieval.search');
  expect(frame['payload'], <String, dynamic>{
    'query': query,
    'limit': limit,
  });
  expect(frame['id'], isA<int>());
  return frame;
}

void _replySearch(
  ScriptedTransport fake,
  Map<String, dynamic> frame,
  Map<String, dynamic> data,
) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': 'retrieval.search',
      'ok': true,
      'data': data,
      'id': frame['id'],
    }),
  );
}

void main() {
  test('retrievalSearch emits retrieval.search verb and decodes entries',
      () async {
    final fake = ScriptedTransport();
    final client = await _connect(fake);

    final sentBefore = fake.sent.length;
    final result = client.retrievalSearch('cat Miso', limit: 5);
    final frame = await _expectSearchFrame(
      fake,
      sentBefore,
      query: 'cat Miso',
      limit: 5,
    );

    _replySearch(fake, frame, <String, dynamic>{
      'available': true,
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'source_id': 'journal-1',
          'kind': 'journal',
          'content': 'Miso the cat slept on the warm keyboard.',
          'score': 0.87,
        },
        <String, dynamic>{
          'source_id': 'summary:2',
          'kind': 'summary',
          'content': 'Miso loves sunny windowsills.',
          'score': 0.42,
        },
      ],
    });

    final entries = await result;
    expect(entries, hasLength(2));
    expect(entries.first['source_id'], 'journal-1');
    expect(entries.first['kind'], 'journal');
    expect(
      entries.first['content'],
      'Miso the cat slept on the warm keyboard.',
    );
    expect(entries.first['score'], closeTo(0.87, 1e-9));
    expect(entries[1]['source_id'], 'summary:2');
    expect(entries[1]['kind'], 'summary');
  });

  test('retrievalSearch decodes to empty when retrieval is unavailable',
      () async {
    final fake = ScriptedTransport();
    final client = await _connect(fake);

    final sentBefore = fake.sent.length;
    final result = client.retrievalSearch('no such memory');
    final frame = await _expectSearchFrame(
      fake,
      sentBefore,
      query: 'no such memory',
      limit: 20,
    );

    // The daemon's current retrieval.search reply when no embeddings
    // backend is wired: both lists present but empty.
    _replySearch(fake, frame, <String, dynamic>{
      'available': false,
      'entries': <dynamic>[],
      'results': <dynamic>[],
    });

    expect(await result, isEmpty);
  });

  test('retrievalSearch falls back to results when entries is empty',
      () async {
    final fake = ScriptedTransport();
    final client = await _connect(fake);

    final sentBefore = fake.sent.length;
    final result = client.retrievalSearch('cat Miso');
    final frame = await _expectSearchFrame(
      fake,
      sentBefore,
      query: 'cat Miso',
      limit: 20,
    );

    _replySearch(fake, frame, <String, dynamic>{
      'available': true,
      'entries': <dynamic>[],
      'results': <Map<String, dynamic>>[
        <String, dynamic>{
          'source_id': 'journal-9',
          'kind': 'journal',
          'content': 'Miso knocked over a cup.',
          'score': 0.66,
        },
      ],
    });

    final entries = await result;
    expect(entries, hasLength(1));
    expect(entries.single['source_id'], 'journal-9');
    expect(entries.single['content'], 'Miso knocked over a cup.');
    expect(entries.single['score'], closeTo(0.66, 1e-9));
  });

  test('unavailable search after mixed scoped hits returns no stale hits',
      () async {
    final fake = ScriptedTransport();
    final client = await _connect(fake);

    final firstSent = fake.sent.length;
    final first = client.retrievalSearch('Miso', limit: 10);
    final firstFrame = await _expectSearchFrame(
      fake,
      firstSent,
      query: 'Miso',
      limit: 10,
    );
    _replySearch(fake, firstFrame, <String, dynamic>{
      'available': true,
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'source_id': 'journal-mixed',
          'kind': 'journal',
          'content': 'Scoped journal hit.',
          'score': 0.9,
        },
        <String, dynamic>{
          'source_id': 'summary-mixed',
          'kind': 'summary',
          'content': 'Scoped summary hit.',
          'score': 0.5,
        },
      ],
      'results': <dynamic>[],
    });
    final hits = await first;
    expect(hits.map((e) => e['source_id']),
        <Object?>['journal-mixed', 'summary-mixed']);
    expect(hits.map((e) => e['kind']), <Object?>['journal', 'summary']);

    final secondSent = fake.sent.length;
    final second = client.retrievalSearch('Miso again', limit: 10);
    final secondFrame = await _expectSearchFrame(
      fake,
      secondSent,
      query: 'Miso again',
      limit: 10,
    );
    _replySearch(fake, secondFrame, <String, dynamic>{
      'available': false,
      'entries': <dynamic>[],
      'results': <dynamic>[],
    });
    expect(await second, isEmpty);
  });
}
