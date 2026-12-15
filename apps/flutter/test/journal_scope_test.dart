// SPDX-License-Identifier: GPL-3.0-or-later

import 'dart:async';
import 'dart:convert';

import 'package:flutter/material.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/features/memory/memory_screen.dart';

import 'support/fakes.dart';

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

Future<void> _pump() => Future<void>.delayed(Duration.zero);

Future<(DaemonClient, FakeTransport)> _connectedClient() async {
  final fake = FakeTransport();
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
  return (client, fake);
}

Map<String, dynamic> _lastRequest(FakeTransport fake) =>
    jsonDecode(fake.sent.last) as Map<String, dynamic>;

void _reply(
  FakeTransport fake,
  Map<String, dynamic> request,
  Object? data, {
  bool ok = true,
}) {
  fake.receive(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': request['action'],
      'ok': ok,
      'id': request['id'],
      if (data != null) 'data': data,
    }),
  );
}

class FakeTransport implements DaemonTransport {
  Uri? connectedEndpoint;
  final StreamController<String> _messages = StreamController<String>.broadcast();
  final StreamController<Object> _errors = StreamController<Object>.broadcast();
  final List<String> sent = <String>[];
  bool connected = false;

  @override
  Stream<String> get messages => _messages.stream;
  @override
  Stream<Object> get errors => _errors.stream;
  @override
  bool get isConnected => connected;
  @override
  Future<void> connect(Uri endpoint) async {
    connectedEndpoint = endpoint;
    connected = true;
  }
  @override
  void send(String frame) => sent.add(frame);
  @override
  Future<void> close() async => connected = false;
  @override
  void dispose() {
    _messages.close();
    _errors.close();
  }
  void receive(String frame) => _messages.add(frame);
  void fail(Object error) => _errors.add(error);
}

void main() {
  test('consecutive journal scopes remain independent', () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final first = client.journalSearch(universeId: 'u1');
    final universe = _lastRequest(fake);
    expect(universe['payload'], {
      'query': '', 'limit': 50, 'universe_id': 'u1',
    });
    _reply(fake, universe, {'entries': []});
    await first;

    final second = client.journalSearch(characterId: 'c2');
    final character = _lastRequest(fake);
    expect(character['payload'], {
      'query': '', 'limit': 50, 'character_id': 'c2',
    });
    _reply(fake, character, {'entries': []});
    await second;
  });

  test('journalSearch sends scope and decodes scoped columns', () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final pending = client.journalSearch(
      characterId: 'c1',
      universeId: 'u1',
    );
    final request = _lastRequest(fake);
    expect(request['action'], 'journal.search');
    final payload = request['payload'] as Map<String, dynamic>;
    expect(payload['character_id'], 'c1');
    expect(payload['universe_id'], 'u1');

    _reply(fake, request, <String, dynamic>{
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'e1',
          'kind': 'note',
          'content': 'scoped',
          'character_id': 'c1',
          'universe_id': 'u1',
        },
      ],
    });
    final rows = await pending;
    expect(rows, hasLength(1));
    expect(rows.first['character_id'], 'c1');
    expect(rows.first['universe_id'], 'u1');
  });

  test('journalAppend sends scope', () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);

    final pending = client.journalAppend(
      'hi',
      characterId: 'c1',
      universeId: 'u1',
    );
    final request = _lastRequest(fake);
    expect(request['action'], 'journal.append');
    final payload = request['payload'] as Map<String, dynamic>;
    expect(payload['character_id'], 'c1');
    expect(payload['universe_id'], 'u1');

    _reply(fake, request, <String, dynamic>{'id': 'e1'});
    expect(await pending, 'e1');
  });

  test('journal append and search share the same non-ASCII scope', () async {
    final (client, fake) = await _connectedClient();
    addTearDown(client.dispose);
    const characterId = 'キャラ-é';
    const universeId = '宇宙-ü';

    final appendPending = client.journalAppend(
      'メモ',
      characterId: characterId,
      universeId: universeId,
    );
    final appendRequest = _lastRequest(fake);
    expect(appendRequest['action'], 'journal.append');
    final appendPayload = appendRequest['payload'] as Map<String, dynamic>;
    expect(appendPayload['character_id'], characterId);
    expect(appendPayload['universe_id'], universeId);
    expect(appendPayload['content'], 'メモ');
    _reply(fake, appendRequest, <String, dynamic>{'id': 'e-非ASCII'});
    expect(await appendPending, 'e-非ASCII');

    final searchPending = client.journalSearch(
      characterId: characterId,
      universeId: universeId,
    );
    final searchRequest = _lastRequest(fake);
    expect(searchRequest['action'], 'journal.search');
    final searchPayload = searchRequest['payload'] as Map<String, dynamic>;
    expect(searchPayload['character_id'], appendPayload['character_id']);
    expect(searchPayload['universe_id'], appendPayload['universe_id']);
    _reply(fake, searchRequest, <String, dynamic>{
      'entries': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'e-非ASCII',
          'kind': 'note',
          'content': 'メモ',
          'character_id': characterId,
          'universe_id': universeId,
        },
      ],
    });
    final rows = await searchPending;
    expect(rows.single['content'], 'メモ');
    expect(rows.single['character_id'], characterId);
    expect(rows.single['universe_id'], universeId);
  });

  testWidgets('memory screen exposes journal scope controls', (tester) async {
    final client = FakeChatClient();
    client.onCall = (String action, Map<String, dynamic>? payload) {
      if (action == 'vault.status') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{
            'available': true,
            'stats': <String, dynamic>{
              'memory': <String, dynamic>{'summaries': 1, 'journalEntries': 2},
            },
          },
        );
      }
      if (action == 'stmm.list') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'summaries': <Map<String, dynamic>>[]},
        );
      }
      if (action == 'journal.search') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'entries': <Map<String, dynamic>>[]},
        );
      }
      if (action == 'retrieval.status') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'available': false},
        );
      }
      if (action == 'settings.get') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'settings': <String, dynamic>{}},
        );
      }
      if (action == 'event_log.recent') {
        return RpcReply(
          action: action,
          ok: true,
          data: <String, dynamic>{'events': <Map<String, dynamic>>[]},
        );
      }
      return RpcReply(action: action, ok: true, data: <String, dynamic>{});
    };
    await tester.pumpWidget(MaterialApp(home: MemoryScreen(client: client)));
    await tester.pumpAndSettle();
    expect(find.byKey(const Key('memory-character-scope')), findsOneWidget);
    expect(find.byKey(const Key('memory-universe-scope')), findsOneWidget);
  });
}
