// SPDX-License-Identifier: MIT

// End-to-end handshake tests with an in-memory fake transport. No socket, no
// daemon, no Flutter binding required.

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

class FakeTransport implements DaemonTransport {
  Uri? connectedEndpoint;
  final StreamController<String> _messages =
      StreamController<String>.broadcast();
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
  Future<void> close() async {
    connected = false;
  }

  @override
  void dispose() {
    _messages.close();
    _errors.close();
  }

  void receive(String frame) => _messages.add(frame);

  void fail(Object error) => _errors.add(error);
}

void main() {
  test('configured CA path reaches the CA-aware transport factory', () async {
    String? capturedCa;
    final fake = FakeTransport();
    final client = DaemonClient(
      caAwareTransportFactory: ({String? caCertPath}) {
        capturedCa = caCertPath;
        return fake;
      },
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    await client.connect(
      const ConnectionSettings(
        host: 'lan.example',
        authToken: 'tok',
        caCertPath: '/tmp/gateway-ca.pem',
      ),
    );
    await _pump();
    expect(fake.connectedEndpoint!.scheme, 'wss');
    expect(capturedCa, '/tmp/gateway-ca.pem');
  });

  test('auth is the first frame, then core.status is probed', () async {
    final fake = FakeTransport();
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

    expect(fake.sent, hasLength(1));
    expect(jsonDecode(fake.sent.first), <String, dynamic>{
      'type': 'auth',
      'authToken': 'tok',
    });
    expect(client.snapshot.state, DaemonConnectionState.authenticating);

    fake.receive('{"type":"auth","ok":true}');
    await _pump();

    expect(fake.sent, hasLength(2));
    final probe = jsonDecode(fake.sent[1]) as Map<String, dynamic>;
    expect(probe['type'], 'rpc');
    expect(probe['action'], 'core.status');
    expect(probe['id'], isA<int>());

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
    expect(client.snapshot.core?.app, 'anima-daemon');
    expect(client.snapshot.core?.isHealthy, isTrue);
  });

  test(
    'auth rejection yields a terminal failed state with a clear reason',
    () async {
      final fake = FakeTransport();
      final client = DaemonClient(
        transportFactory: () => fake,
        authTimeout: const Duration(seconds: 2),
        rpcTimeout: const Duration(seconds: 2),
      );
      addTearDown(client.dispose);

      final connecting = client.connect(
        const ConnectionSettings(authToken: 'bad'),
      );
      await _pump();
      fake.receive(
        '{"type":"error","error":{"code":"invalid_token","message":"invalid token"}}',
      );
      await connecting;

      expect(client.snapshot.state, DaemonConnectionState.failed);
      expect(client.snapshot.error?.code, 'invalid_token');
      expect(fake.sent, hasLength(1)); // no RPC attempted before auth succeeds
    },
  );

  test('disconnect is explicit and does not reconnect', () async {
    final fake = FakeTransport();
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

    await client.disconnect();
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.disconnected);
    expect(client.snapshot.core, isNull);
    expect(fake.connected, isFalse);
    expect(
      client.call('runtime.ping'),
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.notConnected,
        ),
      ),
    );
  });

  test('event frames reach the hook; client re-subscribes to required topics after auth', () async {
    final fake = FakeTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    GatewayEventFrame? seen;
    final unsubscribe = client.onEvent((event) => seen = event);
    addTearDown(unsubscribe);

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

    fake.receive(
      '{"type":"event","topic":"status.changed","data":{"store_health":"ok"}}',
    );
    await _pump();

    expect(seen?.topic, EventTopic.statusChanged);
    final subscriptions = fake.sent
        .map((frame) => jsonDecode(frame) as Map<String, dynamic>)
        .where((frame) => frame['action'] == 'event.subscribe')
        .toList();
    expect(subscriptions, hasLength(5));
    expect(subscriptions.map((frame) => frame['payload']).toList(), <Object>[
      <String, dynamic>{
        'topics': <String>['token.delta'],
      },
      <String, dynamic>{
        'topics': <String>['settings.changed'],
      },
      <String, dynamic>{
        'topics': <String>['presence.changed'],
      },
      <String, dynamic>{
        'topics': <String>['status.changed'],
      },
      <String, dynamic>{
        'topics': <String>['acp.event'],
      },
    ]);
  });

  test('a reconnect re-subscribes on the fresh authenticated socket', () async {
    final transports = <FakeTransport>[];
    final client = DaemonClient(
      transportFactory: () {
        final transport = FakeTransport();
        transports.add(transport);
        return transport;
      },
      reconnectPolicy: const ReconnectPolicy(
        initialDelay: Duration(milliseconds: 10),
        jitterRatio: 0,
      ),
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    final first = transports.single;
    first.receive('{"type":"auth","ok":true}');
    await _pump();
    final probe = jsonDecode(first.sent[1]) as Map<String, dynamic>;
    first.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'core.status',
        'ok': true,
        'data': _healthyCore,
        'id': probe['id'],
      }),
    );
    await connecting;

    // Drop the authenticated socket; subscriptions are per-socket, so the
    // fresh peer must opt in again.
    first.fail(const TransportClosed());
    await Future<void>.delayed(const Duration(milliseconds: 40));
    expect(transports, hasLength(2), reason: 'a fresh transport was opened');
    final fresh = transports.last;
    final events = <GatewayEventFrame>[];
    final unsubscribe = client.onEvent(events.add);
    addTearDown(unsubscribe);
    fresh.receive('{"type":"auth","ok":true}');
    await _pump();
    final freshProbe = jsonDecode(fresh.sent[1]) as Map<String, dynamic>;
    fresh.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'core.status',
        'ok': true,
        'data': _healthyCore,
        'id': freshProbe['id'],
      }),
    );
    await _pump();

    for (final transport in transports) {
      final subscriptions = transport.sent
          .map((frame) => jsonDecode(frame) as Map<String, dynamic>)
          .where((frame) => frame['action'] == 'event.subscribe')
          .toList();
      expect(subscriptions.map((frame) => frame['payload']).toList(), <Object>[
        <String, dynamic>{
          'topics': <String>['token.delta'],
        },
        <String, dynamic>{
          'topics': <String>['settings.changed'],
        },
        <String, dynamic>{
          'topics': <String>['presence.changed'],
        },
        <String, dynamic>{
          'topics': <String>['status.changed'],
        },
        <String, dynamic>{
          'topics': <String>['acp.event'],
        },
      ], reason: 'every authenticated socket re-subscribes to all five topics');
    }

    // An event on the fresh socket must reach a hook registered before it.
    fresh.receive(
      '{"type":"event","topic":"token.delta","data":{"delta":"fresh","message_id":"m-1"}}',
    );
    await _pump();
    expect(events.single.topic, EventTopic.tokenDelta);
    expect(events.single.data['delta'], 'fresh');
  });

  test('pending request is interrupted by transport close', () async {
    final fake = FakeTransport();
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

    final pending = client.call('runtime.ping');
    final pendingExpectation = expectLater(
      pending,
      throwsA(
        isA<DaemonClientException>()
            .having((e) => e.kind, 'kind', DaemonFailureKind.transport)
            .having((e) => e.message, 'message', 'Gateway connection closed.'),
      ),
    );
    await _pump();
    fake.fail(const TransportClosed());
    await pendingExpectation;
  });

  test('one rejected subscribe topic does not silence the other', () async {
    final fake = FakeTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    final events = <GatewayEventFrame>[];
    final unsubscribe = client.onEvent(events.add);
    addTearDown(unsubscribe);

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

    final subscriptions = fake.sent
        .map((frame) => jsonDecode(frame) as Map<String, dynamic>)
        .where((frame) => frame['action'] == 'event.subscribe')
        .toList();
    expect(subscriptions, hasLength(5));

    // An older daemon rejects settings.changed but accepts token.delta.
    for (final frame in subscriptions) {
      final topics = (frame['payload'] as Map<String, dynamic>)['topics'];
      final rejected = topics is List && topics.contains('settings.changed');
      fake.receive(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'event.subscribe',
          'ok': !rejected,
          'error': rejected
              ? <String, dynamic>{
                  'code': 'rpc_bad_topic',
                  'message': 'unknown topic',
                }
              : null,
          'id': frame['id'],
        }),
      );
    }
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.connected);
    expect(client.snapshot.error?.code, 'rpc_bad_topic');
    fake.receive(
      '{"type":"event","topic":"token.delta","data":{"delta":"still-here"}}',
    );
    await _pump();
    expect(events.single.data['delta'], 'still-here');
  });

  test('authenticated client pings on its heartbeat interval', () async {
    final fake = FakeTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
      heartbeatInterval: const Duration(milliseconds: 10),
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

    // The daemon reaps a peer that sends nothing for DEAD_PEER_TTL (75 s), so
    // an authenticated client must keep the link warm without user activity.
    await Future<void>.delayed(const Duration(milliseconds: 45));
    final pings = fake.sent.where((f) => f.contains('"ping"')).length;
    expect(pings, greaterThanOrEqualTo(2));

    await client.disconnect();
    final afterDisconnect = fake.sent.length;
    await Future<void>.delayed(const Duration(milliseconds: 45));
    expect(
      fake.sent.length,
      afterDisconnect,
      reason: 'heartbeat stops on disconnect',
    );
  });

  test('heartbeat does not start before authentication', () async {
    final fake = FakeTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
      heartbeatInterval: const Duration(milliseconds: 10),
    );
    addTearDown(client.dispose);

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await Future<void>.delayed(const Duration(milliseconds: 45));

    // Only the auth frame may be on the wire while unauthenticated.
    expect(fake.sent, hasLength(1));
    expect(jsonDecode(fake.sent.single)['type'], 'auth');

    fake.receive(
      '{"type":"error","error":{"code":"invalid_token","message":"no"}}',
    );
    await connecting;
  });

  // --- Verb wrappers (chat.cancel + completeness rows) ---------------------

  Future<(DaemonClient, FakeTransport)> connectedClient() async {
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

  Map<String, dynamic> lastRequest(FakeTransport fake) =>
      jsonDecode(fake.sent.last) as Map<String, dynamic>;

  void reply(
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
        if (data != null) 'data': data,
        if (!ok)
          'error': <String, dynamic>{
            'code': 'rpc_error',
            'message': 'verb failed',
          },
        'id': request['id'],
      }),
    );
  }

  test('reversed replies with intervening event resolve matching calls', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);
    final events = <GatewayEventFrame>[];
    client.onEvent(events.add);

    final callA = client.call('alpha.action');
    final requestA = lastRequest(fake);
    final callB = client.call('beta.action');
    final requestB = lastRequest(fake);
    expect(requestA['action'], 'alpha.action');
    expect(requestB['action'], 'beta.action');
    expect(requestA['id'], isNot(requestB['id']));

    reply(fake, requestB, <String, dynamic>{'which': 'b'});
    fake.receive(
      '{"type":"event","topic":"status.changed","data":{"also":"here"}}',
    );
    reply(fake, requestA, <String, dynamic>{'which': 'a'});
    await _pump();

    expect((await callA).data, <String, dynamic>{'which': 'a'});
    expect((await callB).data, <String, dynamic>{'which': 'b'});
    expect(events, hasLength(1));
    expect(events.single.topic, EventTopic.statusChanged);
    expect(events.single.data, <String, dynamic>{'also': 'here'});
  });

  test('paged list wrappers forward daemon keyset cursors verbatim', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    // Two turns share a timestamp: the daemon breaks the tie with rowId, and
    // that composite must survive the round trip unchanged.
    final historyCursor = <String, dynamic>{'createdAt': 20, 'rowId': 4};
    final history = client.chatHistoryPage('s1', limit: 2);
    final historyRequest = lastRequest(fake);
    expect(historyRequest['action'], 'chat.history');
    expect(historyRequest['payload'], <String, dynamic>{
      'session_id': 's1',
      'limit': 2,
    });
    reply(fake, historyRequest, <String, dynamic>{
      'sessionId': 's1',
      'messages': <Map<String, dynamic>>[
        <String, dynamic>{
          'role': 'assistant',
          'content': 'old',
          'createdAt': 20,
          'rowId': 4,
        },
        <String, dynamic>{
          'role': 'user',
          'content': 'new',
          'createdAt': 20,
          'rowId': 7,
        },
      ],
      'limit': 2,
      'truncated': true,
      'cursor': historyCursor,
    });
    final historyPage = await history;
    expect(historyPage.items, hasLength(2));
    expect(historyPage.truncated, isTrue);
    expect(historyPage.nextCursor, historyCursor);

    final moreHistory = client.chatHistoryPage(
      's1',
      limit: 2,
      cursor: historyPage.nextCursor,
    );
    expect(lastRequest(fake)['payload'], <String, dynamic>{
      'session_id': 's1',
      'limit': 2,
      'cursor': historyCursor,
    });
    reply(fake, lastRequest(fake), <String, dynamic>{
      'messages': <Map<String, dynamic>>[],
      'truncated': false,
    });
    expect((await moreHistory).nextCursor, isNull);

    final cardCursor = <String, dynamic>{'updatedAt': 100, 'rowId': 9};
    final cards = client.cardsListPage(limit: 1);
    expect(lastRequest(fake)['payload'], <String, dynamic>{'limit': 1});
    reply(fake, lastRequest(fake), <String, dynamic>{
      'cards': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'c1'},
      ],
      'truncated': true,
      'cursor': cardCursor,
    });
    final cardPage = await cards;
    expect(cardPage.items.single['id'], 'c1');
    expect(cardPage.truncated, isTrue);
    expect(cardPage.nextCursor, cardCursor);

    final moreCards = client.cardsListPage(
      limit: 1,
      cursor: cardPage.nextCursor,
    );
    expect(lastRequest(fake)['payload'], <String, dynamic>{
      'limit': 1,
      'cursor': cardCursor,
    });
    reply(fake, lastRequest(fake), <String, dynamic>{
      'cards': <Map<String, dynamic>>[],
      'truncated': false,
    });
    final lastCardPage = await moreCards;
    expect(lastCardPage.items, isEmpty);
    expect(lastCardPage.truncated, isFalse);
    expect(lastCardPage.nextCursor, isNull);

    final sessionCursor = <String, dynamic>{'updatedAt': 200, 'rowId': 11};
    final sessions = client.sessionsListPage(limit: 1);
    expect(lastRequest(fake)['payload'], <String, dynamic>{'limit': 1});
    reply(fake, lastRequest(fake), <String, dynamic>{
      'sessions': <Map<String, dynamic>>[
        <String, dynamic>{'id': 's1'},
      ],
      'truncated': true,
      'cursor': sessionCursor,
    });
    final sessionPage = await sessions;
    expect(sessionPage.items.single['id'], 's1');
    expect(sessionPage.truncated, isTrue);
    expect(sessionPage.nextCursor, sessionCursor);

    final moreSessions = client.sessionsListPage(
      limit: 1,
      cursor: sessionPage.nextCursor,
    );
    expect(lastRequest(fake)['payload'], <String, dynamic>{
      'limit': 1,
      'cursor': sessionCursor,
    });
    reply(fake, lastRequest(fake), <String, dynamic>{
      'sessions': <Map<String, dynamic>>[],
      'truncated': false,
    });
    expect((await moreSessions).nextCursor, isNull);
  });

  test('paged list wrappers keep legacy numeric cursors working', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final history = client.chatHistoryPage('s1', limit: 1);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'messages': <Map<String, dynamic>>[
        <String, dynamic>{'role': 'user', 'content': 'old', 'createdAt': 20},
      ],
      'truncated': true,
    });
    expect((await history).nextCursor, 20);
    final moreHistory = client.chatHistoryPage('s1', cursor: 20);
    expect(lastRequest(fake)['payload']['cursor'], 20);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'messages': <Map<String, dynamic>>[],
      'truncated': false,
    });
    await moreHistory;

    final cards = client.cardsListPage(limit: 1);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'cards': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'c1'},
      ],
      'truncated': true,
    });
    expect((await cards).nextCursor, 1);
    final moreCards = client.cardsListPage(limit: 1, cursor: 1);
    expect(lastRequest(fake)['payload']['cursor'], 1);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'cards': <Map<String, dynamic>>[],
      'truncated': false,
    });
    await moreCards;

    final sessions = client.sessionsListPage(limit: 1);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'sessions': <Map<String, dynamic>>[
        <String, dynamic>{'id': 's1'},
      ],
      'truncated': true,
    });
    expect((await sessions).nextCursor, 1);
    final moreSessions = client.sessionsListPage(limit: 1, cursor: 1);
    expect(lastRequest(fake)['payload']['cursor'], 1);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'sessions': <Map<String, dynamic>>[],
      'truncated': false,
    });
    await moreSessions;
  });

  test('memory delete wrappers send ids and decode bool replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final summary = client.stmmDelete('day-1');
    final summaryRequest = lastRequest(fake);
    expect(summaryRequest['action'], 'stmm.delete');
    expect(summaryRequest['payload'], <String, dynamic>{'id': 'day-1'});
    reply(fake, summaryRequest, <String, dynamic>{'deleted': true});
    expect(await summary, isTrue);

    final entry = client.journalDelete('e1');
    final entryRequest = lastRequest(fake);
    expect(entryRequest['action'], 'journal.delete');
    expect(entryRequest['payload'], <String, dynamic>{'id': 'e1'});
    reply(fake, entryRequest, <String, dynamic>{'deleted': false});
    expect(await entry, isFalse);

    final malformed = client.journalDelete('e2');
    reply(fake, lastRequest(fake), <String, dynamic>{});
    await expectLater(
      malformed,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
  });

  test('echo wrappers send wire shapes and decode replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final upsert = client.echoUpsert(
      id: 'chip-1',
      characterId: 'char-1',
      chipJson: '{"content":"lanterns","type":"mood"}',
    );
    final upsertRequest = lastRequest(fake);
    expect(upsertRequest['action'], 'echo.upsert');
    expect(upsertRequest['payload'], <String, dynamic>{
      'id': 'chip-1',
      'character_id': 'char-1',
      'chip_json': '{"content":"lanterns","type":"mood"}',
    });
    reply(fake, upsertRequest, <String, dynamic>{'ok': true});
    expect(await upsert, isTrue);

    final list = client.echoList('char-1');
    final listRequest = lastRequest(fake);
    expect(listRequest['action'], 'echo.list');
    expect(listRequest['payload'], <String, dynamic>{'character_id': 'char-1'});
    reply(fake, listRequest, <String, dynamic>{
      'chips': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'chip-1',
          'character_id': 'char-1',
          'chip_json': '{"content":"lanterns","type":"mood"}',
        },
        <String, dynamic>{'id': 'chip-2'},
      ],
    });
    final chips = await list;
    expect(chips, hasLength(1));
    expect(chips.single.id, 'chip-1');
    expect(chips.single.characterId, 'char-1');
    expect(chips.single.chipJson, '{"content":"lanterns","type":"mood"}');

    final del = client.echoDelete('chip-1');
    final deleteRequest = lastRequest(fake);
    expect(deleteRequest['action'], 'echo.delete');
    expect(deleteRequest['payload'], <String, dynamic>{'id': 'chip-1'});
    reply(fake, deleteRequest, <String, dynamic>{'ok': false});
    expect(await del, isFalse);

    final malformed = client.echoDelete('chip-2');
    reply(fake, lastRequest(fake), <String, dynamic>{});
    await expectLater(
      malformed,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );
  });

  test(
    'stmmUpsert sends the wire payload and returns the upserted count',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final block = <String, dynamic>{
        'id': 'summary-1',
        'day': '2026-11-25',
        'content': 'A summary',
        'tokenEstimate': 3,
        'sourceSessionIds': <String>['s1'],
        'createdAt': 1764000000000000,
      };
      final pending = client.stmmUpsert(<Map<String, dynamic>>[block]);
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.upsert');
      expect(request['payload'], <String, dynamic>{
        'blocks': <Map<String, dynamic>>[block],
      });
      reply(fake, request, <String, dynamic>{'upserted': 1});
      expect(await pending, 1);

      final sentBeforeEmpty = fake.sent.length;
      expect(await client.stmmUpsert(const <Map<String, dynamic>>[]), 0);
      expect(
        fake.sent.length,
        sentBeforeEmpty,
        reason: 'an empty batch must not reach the wire',
      );
    },
  );

  test('stmmUpsert chunks at the daemon cap and sums replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);
    final blocks = List<Map<String, dynamic>>.generate(201, (i) {
      return <String, dynamic>{
        'id': 'b$i',
        'day': '2026-11-25',
        'content': 'Summary $i',
        'tokenEstimate': 2,
        'sourceSessionIds': <String>[],
        'createdAt': i,
      };
    });
    final pending = client.stmmUpsert(blocks);
    final chunks = <Map<String, dynamic>>[];
    for (var i = 0; i < 3; i++) {
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.upsert');
      final sent = request['payload']!['blocks'] as List<dynamic>;
      expect(sent.length, i == 2 ? 1 : 100);
      chunks.addAll(sent.cast<Map<String, dynamic>>());
      reply(fake, request, <String, dynamic>{'upserted': sent.length});
      if (i < 2) await _pump();
    }
    expect(chunks, blocks);
    expect(await pending, 201);
  });

  test('stmmUpsert allowlists wire fields and defaults missing ones', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final pending = client.stmmUpsert(<Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'b1',
        'day': '2026-11-25',
        'content': 'Summary',
        'extra': 'client-only field',
        'sourceSessionIds': <dynamic>['s1', 42],
      },
    ]);
    final request = lastRequest(fake);
    expect(request['action'], 'stmm.upsert');
    final sent =
        (request['payload']!['blocks'] as List<dynamic>).single
            as Map<String, dynamic>;
    expect(sent, <String, dynamic>{
      'id': 'b1',
      'day': '2026-11-25',
      'content': 'Summary',
      'tokenEstimate': 0,
      'sourceSessionIds': <String>['s1'],
      'createdAt': 0,
    });
    reply(fake, request, <String, dynamic>{'upserted': 1});
    expect(await pending, 1);
  });

  test(
    'stmmUpsert rejects blocks missing required fields before any RPC',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);
      final base = <String, dynamic>{
        'id': 'b1',
        'day': '2026-11-25',
        'content': 'A summary',
      };
      final sentBefore = fake.sent.length;
      for (final bad in <Map<String, dynamic>>[
        <String, dynamic>{...base, 'id': ''},
        <String, dynamic>{...base, 'day': '25-11-2026'},
        <String, dynamic>{...base, 'content': '  '},
      ]) {
        await expectLater(
          client.stmmUpsert(<Map<String, dynamic>>[bad]),
          throwsA(
            isA<DaemonClientException>().having(
              (e) => e.kind,
              'kind',
              DaemonFailureKind.protocol,
            ),
          ),
        );
      }
      expect(fake.sent.length, sentBefore);
    },
  );

  test(
    'cancelChat sends chat.cancel with session_id and reads cancelled',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final pending = client.cancelChat('s1');
      final request = lastRequest(fake);
      expect(request['action'], 'chat.cancel');
      expect(request['payload'], <String, dynamic>{'session_id': 's1'});

      reply(fake, request, <String, dynamic>{'cancelled': true});
      expect(await pending, isTrue);
    },
  );

  test(
    'cancelChat surfaces a failed rpc reply as DaemonClientException',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final pending = client.cancelChat('s1');
      reply(fake, lastRequest(fake), null, ok: false);
      await expectLater(
        pending,
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.rpc,
          ),
        ),
      );
    },
  );

  test('list verbs decode their data arrays', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final cases =
        <(Future<List<Map<String, dynamic>>> Function(), String, String)>[
          (() => client.stmmList(), 'stmm.list', 'summaries'),
          (() => client.journalSearch(), 'journal.search', 'entries'),
          (() => client.cardsList(), 'cards.list', 'cards'),
          (() => client.sessionsList(), 'sessions.list', 'sessions'),
        ];
    for (final (invoke, action, key) in cases) {
      final pending = invoke();
      final request = lastRequest(fake);
      expect(request['action'], action);
      reply(fake, request, <String, dynamic>{
        key: <Map<String, dynamic>>[
          <String, dynamic>{'id': 'x'},
        ],
      });
      final rows = await pending;
      expect(rows, hasLength(1));
      expect(rows.first['id'], 'x');
    }
  });

  test('scalar verbs decode their reply fields', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    Future<T> run<T>(
      String action,
      Future<T> Function() invoke,
      Object? data,
      Object? expected,
    ) async {
      final pending = invoke();
      final request = lastRequest(fake);
      expect(request['action'], action);
      reply(fake, request, data);
      final value = await pending;
      expect(value, expected);
      return value;
    }

    await run(
      'journal.append',
      () => client.journalAppend('hi'),
      <String, dynamic>{'id': 'e1'},
      'e1',
    );
    await run('retrieval.status', client.retrievalStatus, <String, dynamic>{
      'available': true,
    }, true);
    await run(
      'vault.status',
      client.vaultStatus,
      <String, dynamic>{
        'available': true,
        'stats': <String, dynamic>{
          'memory': <String, dynamic>{'summaries': 1},
        },
      },
      <String, dynamic>{
        'available': true,
        'stats': <String, dynamic>{
          'memory': <String, dynamic>{'summaries': 1},
        },
      },
    );
    await run(
      'sessions.export',
      () => client.sessionsExport('s1'),
      <String, dynamic>{'jsonl': '{}\n'},
      '{}\n',
    );
    // A missing session is a successful `false`, not an exception.
    await run(
      'sessions.delete',
      () => client.sessionsDelete('gone'),
      <String, dynamic>{'deleted': false},
      false,
    );
    expect(lastRequest(fake)['payload'], <String, dynamic>{
      'sessionId': 'gone',
    });
    await run(
      'sessions.delete',
      () => client.sessionsDelete('s1'),
      <String, dynamic>{'deleted': true},
      true,
    );
    expect(lastRequest(fake)['payload'], <String, dynamic>{'sessionId': 's1'});
    await run(
      'cards.get',
      () => client.cardsGet('c1'),
      <String, dynamic>{
        'card': <String, dynamic>{'id': 'c1'},
        'id': 'c1',
      },
      <String, dynamic>{'id': 'c1'},
    );

    {
      final pending = client.stmmRebuild();
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.rebuild');
      expect(request['payload'], <String, dynamic>{});
      reply(fake, request, <String, dynamic>{
        'created': 1,
        'updated': 2,
        'skipped': 3,
        'pruned': 4,
      });
      final rebuilt = await pending;
      expect(rebuilt.created, 1);
      expect(rebuilt.updated, 2);
      expect(rebuilt.skipped, 3);
      expect(rebuilt.pruned, 4);
    }
    {
      final pending = client.stmmRebuild(providerId: 'p', model: 'm');
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.rebuild');
      expect(request['payload'], <String, dynamic>{
        'provider_id': 'p',
        'model': 'm',
      });
      reply(fake, request, <String, dynamic>{
        'created': 0,
        'updated': 0,
        'skipped': 0,
        'pruned': 0,
      });
      await pending;
    }

    final importing = client.cardsImport(card: <String, dynamic>{'id': 'c1'});
    final importRequest = lastRequest(fake);
    expect(importRequest['action'], 'cards.import');
    reply(fake, importRequest, <String, dynamic>{
      'id': 'c1',
      'name': 'One',
      'renamed': false,
    });
    final imported = await importing;
    expect(imported.id, 'c1');
  });

  test('card verbs send the fixed payloads and decode their replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    // cards.list pages with an explicit limit.
    final listing = client.cardsList(limit: 5);
    final listRequest = lastRequest(fake);
    expect(listRequest['action'], 'cards.list');
    expect(listRequest['payload'], <String, dynamic>{'limit': 5});
    reply(fake, listRequest, <String, dynamic>{
      'cards': <Map<String, dynamic>>[
        <String, dynamic>{'id': 'c1', 'name': 'One'},
      ],
      'truncated': false,
    });
    expect((await listing).single['name'], 'One');

    // cards.create sends {name, document} and reads {id, name}.
    final document = <String, dynamic>{
      'name': 'One',
      'spec': 'chara_card_v2',
      'data': <String, dynamic>{'description': 'first'},
    };
    final creating = client.cardsCreate(name: 'One', document: document);
    final createRequest = lastRequest(fake);
    expect(createRequest['action'], 'cards.create');
    expect(createRequest['payload'], <String, dynamic>{
      'name': 'One',
      'document': document,
    });
    reply(fake, createRequest, <String, dynamic>{'id': 'c1', 'name': 'One'});
    final created = await creating;
    expect(created.id, 'c1');
    expect(created.name, 'One');
    expect(created.updated, isFalse);

    // onboardingCommitStarter sends {name, document} to the atomic verb.
    final committing = client.onboardingCommitStarter(
      name: 'One',
      document: document,
    );
    final commitRequest = lastRequest(fake);
    expect(commitRequest['action'], 'onboarding.commit_starter');
    expect(commitRequest['payload'], <String, dynamic>{
      'name': 'One',
      'document': document,
    });
    reply(fake, commitRequest, <String, dynamic>{'id': 'c2', 'name': 'One'});
    final committed = await committing;
    expect(committed.id, 'c2');
    expect(committed.name, 'One');

    // cards.update sends {id, name, document} and requires updated:true.
    final updating = client.cardsUpdate(
      id: 'c1',
      name: null,
      document: <String, dynamic>{
        ...document,
        'data': <String, dynamic>{'description': 'second'},
      },
    );
    final updateRequest = lastRequest(fake);
    expect(updateRequest['action'], 'cards.update');
    expect(updateRequest['payload'], <String, dynamic>{
      'id': 'c1',
      'name': null,
      'document': <String, dynamic>{
        ...document,
        'data': <String, dynamic>{'description': 'second'},
      },
    });
    reply(fake, updateRequest, <String, dynamic>{
      'id': 'c1',
      'name': 'One',
      'updated': true,
    });
    final updated = await updating;
    expect(updated.updated, isTrue);
    expect(updated.id, 'c1');

    // cards.update without updated:true is a protocol error, not a false save.
    final lying = client.cardsUpdate(id: 'c1', name: null, document: document);
    reply(fake, lastRequest(fake), <String, dynamic>{
      'id': 'c1',
      'name': 'One',
      'updated': false,
    });
    await expectLater(
      lying,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.protocol,
        ),
      ),
    );

    // cards.import sends {card} (or {pngBase64}) and reads {id, name, renamed}.
    final importing = client.cardsImport(card: document);
    final importRequest = lastRequest(fake);
    expect(importRequest['action'], 'cards.import');
    expect(importRequest['payload'], <String, dynamic>{'card': document});
    reply(fake, importRequest, <String, dynamic>{
      'id': 'c2',
      'name': 'One (2)',
      'renamed': true,
    });
    final imported = await importing;
    expect(imported.id, 'c2');
    expect(imported.name, 'One (2)');
    expect(imported.renamed, isTrue);

    final importingPng = client.cardsImport(pngBase64: 'aGk=');
    final pngRequest = lastRequest(fake);
    expect(pngRequest['payload'], <String, dynamic>{'pngBase64': 'aGk='});
    reply(fake, pngRequest, <String, dynamic>{
      'id': 'c3',
      'name': 'Three',
      'renamed': false,
    });
    expect((await importingPng).name, 'Three');

    // cards.delete sends {id}; a missing card is a successful false.
    final deleting = client.cardsDelete('gone');
    final deleteRequest = lastRequest(fake);
    expect(deleteRequest['action'], 'cards.delete');
    expect(deleteRequest['payload'], <String, dynamic>{'id': 'gone'});
    reply(fake, deleteRequest, <String, dynamic>{'deleted': false});
    expect(await deleting, isFalse);

    final deletingExisting = client.cardsDelete('c1');
    reply(fake, lastRequest(fake), <String, dynamic>{'deleted': true});
    expect(await deletingExisting, isTrue);
  });

  test(
    'cards.import without a card or png is rejected before the wire',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      await expectLater(
        client.cardsImport(),
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.protocol,
          ),
        ),
      );
      // Setup frames (auth, health probe, topic subscriptions) are expected;
      // what matters is that no cards.import frame was sent.
      expect(
        fake.sent
            .map((frame) => jsonDecode(frame) as Map<String, dynamic>)
            .where((frame) => frame['action'] == 'cards.import'),
        isEmpty,
      );
    },
  );

  test(
    'chat.history decodes bare and wrapped payloads; rpc failure throws',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final bare = client.chatHistory('s1');
      final bareRequest = lastRequest(fake);
      expect(bareRequest['action'], 'chat.history');
      expect(bareRequest['payload'], <String, dynamic>{
        'session_id': 's1',
        'limit': 50,
      });
      reply(fake, bareRequest, <Object>[
        <String, dynamic>{'role': 'user', 'content': 'hi'},
      ]);
      expect(await bare, hasLength(1));

      final wrapped = client.chatHistory('s1');
      reply(fake, lastRequest(fake), <String, dynamic>{
        'messages': <Object>[
          <String, dynamic>{'role': 'assistant', 'content': 'yo'},
        ],
      });
      expect((await wrapped).single['content'], 'yo');

      final failing = client.chatHistory('s1');
      reply(fake, lastRequest(fake), null, ok: false);
      await expectLater(failing, throwsA(isA<DaemonClientException>()));
    },
  );

  test('settings.get decodes the JSON string; settings.set round-trips the section', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final reading = client.settingsGet('general');
    final getRequest = lastRequest(fake);
    expect(getRequest['action'], 'settings.get');
    expect(getRequest['payload'], <String, dynamic>{'section': 'general'});
    reply(fake, getRequest, <String, dynamic>{
      'section': 'general',
      'settings': '{"language":"en","remoteSyncEnabled":false}',
    });
    expect(await reading, <String, dynamic>{
      'language': 'en',
      'remoteSyncEnabled': false,
    });

    final writing = client.settingsSet('general', <String, dynamic>{
      'language': 'ja',
    });
    final setRequest = lastRequest(fake);
    expect(setRequest['action'], 'settings.set');
    expect(setRequest['payload']['section'], 'general');
    reply(fake, setRequest, <String, dynamic>{'ok': true});
    expect(await writing, isTrue);
  });

  test(
    'providersModels decodes the reply and rejects a non-map payload',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final ok = client.providersModels('p1');
      final okRequest = lastRequest(fake);
      expect(okRequest['action'], 'providers.models');
      expect(okRequest['payload'], <String, dynamic>{'providerId': 'p1'});
      reply(fake, okRequest, <String, dynamic>{
        'providerId': 'p1',
        'models': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'm1'},
        ],
      });
      final decoded = await ok;
      expect(decoded.$1, 'p1');
      expect(decoded.$2, hasLength(1));
      expect(decoded.$2.first['id'], 'm1');

      // A non-map data payload is a protocol error, not a cast crash.
      final malformed = client.providersModels('p1');
      reply(fake, lastRequest(fake), <Object>['not', 'a', 'map']);
      await expectLater(
        malformed,
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.protocol,
          ),
        ),
      );
    },
  );

  // --- Vault archive and history media scrub verbs -------------------------

  test('vaultArchiveCollect sends allowed domains and decodes the reply', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final pending = client.vaultArchiveCollect(<String>['chats', 'memory']);
    final request = lastRequest(fake);
    expect(request['action'], 'vault.archive.collect');
    expect(request['payload'], <String, dynamic>{
      'domains': <String>['chats', 'memory'],
    });
    reply(fake, request, <String, dynamic>{
      'archive': 'YWJj',
      'bytes': 3,
      'domains': <String>['chats', 'memory'],
    });
    final archive = await pending;
    expect(archive.archive, 'YWJj');
    expect(archive.bytes, 3);
    expect(archive.domains, <String>['chats', 'memory']);

    // Provider configuration carries credentials and must never cross the wire.
    expect(
      client.vaultArchiveCollect(<String>['providers']),
      throwsA(isA<DaemonClientException>()),
    );
    expect(
      fake.sent
          .map((f) => jsonDecode(f) as Map<String, dynamic>)
          .where((f) => f['action'] == 'vault.archive.collect')
          .length,
      1,
      reason: 'no request reached the socket',
    );
  });

  test(
    'vaultArchiveInspect decodes metadata only and refuses failed replies',
    () async {
      final (client, fake) = await connectedClient();
      addTearDown(client.dispose);

      final pending = client.vaultArchiveInspect('YWJj');
      final request = lastRequest(fake);
      expect(request['action'], 'vault.archive.inspect');
      expect(request['payload'], <String, dynamic>{'archive': 'YWJj'});
      reply(fake, request, <String, dynamic>{
        'format': 'airi-vault',
        'version': 1,
        'createdAt': 1700000000000,
        'includesSecrets': false,
        'domains': <Map<String, dynamic>>[
          <String, dynamic>{'domain': 'chats', 'sessions': 1},
        ],
        'sessionCount': 1,
        'messageCount': 2,
        'companionNames': <String>['no-name-should-be-rendered'],
      });
      final report = await pending;
      expect(report.format, 'airi-vault');
      expect(report.version, 1);
      expect(report.createdAt, 1700000000000);
      expect(report.includesSecrets, isFalse);
      expect(report.sessionCount, 1);
      expect(report.messageCount, 2);
      expect(report.companionCount, 1);
      expect(report.domains.single['domain'], 'chats');

      final failing = client.vaultArchiveInspect('YWJj');
      reply(fake, lastRequest(fake), null, ok: false);
      await expectLater(
        failing,
        throwsA(
          isA<DaemonClientException>().having(
            (e) => e.kind,
            'kind',
            DaemonFailureKind.rpc,
          ),
        ),
      );
    },
  );

  test('vaultArchiveApply and sessionsMediaScrub decode gated replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final applying = client.vaultArchiveApply('YWJj');
    final applyRequest = lastRequest(fake);
    expect(applyRequest['action'], 'vault.archive.apply');
    expect(applyRequest['payload'], <String, dynamic>{'archive': 'YWJj'});
    reply(fake, applyRequest, <String, dynamic>{
      'sessionsInserted': 1,
      'sessionsSkipped': 2,
      'messagesInserted': 3,
      'messagesSkipped': 4,
      'summariesInserted': 5,
      'journalEntriesInserted': 6,
      'applied': <String>['chats', 'memory'],
      'notApplied': <String>['characters'],
    });
    final applied = await applying;
    expect(applied.sessionsInserted, 1);
    expect(applied.sessionsSkipped, 2);
    expect(applied.messagesInserted, 3);
    expect(applied.messagesSkipped, 4);
    expect(applied.summariesInserted, 5);
    expect(applied.journalEntriesInserted, 6);
    expect(applied.applied, <String>['chats', 'memory']);
    expect(applied.notApplied, <String>['characters']);

    final scrubbing = client.sessionsMediaScrub(createBackup: true);
    final scrubRequest = lastRequest(fake);
    expect(scrubRequest['action'], 'sessions.media.scrub');
    expect(scrubRequest['payload'], <String, dynamic>{'createBackup': true});
    reply(fake, scrubRequest, <String, dynamic>{
      'imagesFound': 2,
      'bytesExtracted': 128,
      'sessionsScanned': 1,
      'backupPath': '/tmp/backup.zip',
    });
    final scrubbed = await scrubbing;
    expect(scrubbed.imagesFound, 2);
    expect(scrubbed.bytesExtracted, 128);
    expect(scrubbed.sessionsScanned, 1);
    expect(scrubbed.backupPath, '/tmp/backup.zip');

    // A denial of a gated verb is an exception, never a successful zero report.
    final denied = client.sessionsMediaScrub(createBackup: false);
    reply(fake, lastRequest(fake), null, ok: false);
    await expectLater(
      denied,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.kind,
          'kind',
          DaemonFailureKind.rpc,
        ),
      ),
    );
  });

  // --- Event subscribers and pre-auth transport recovery -------------------

  test('event listeners are independent and unsubscribe cleanly', () async {
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () => fake,
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    final unsubscribeThrowing = client.onEvent((event) {
      if (event.topic == EventTopic.tokenDelta) {
        (event.data['session_id'] as String).trim();
      }
      throw StateError('raw listener failed');
    });
    final presence = <PresenceChangedData>[];
    client.onPresenceChanged((_) => throw StateError('typed listener failed'));
    client.onPresenceChanged(presence.add);
    final first = <GatewayEventFrame>[];
    final second = <GatewayEventFrame>[];
    final unsubscribeFirst = client.onEvent(first.add);
    client.onEvent(second.add);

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

    fake.receive(
      '{"type":"event","topic":"status.changed","data":{"store_health":"ok"}}',
    );
    await _pump();
    expect(first, hasLength(1));
    expect(second, hasLength(1));

    unsubscribeFirst();
    fake.receive(
      '{"type":"event","topic":"status.changed","data":{"store_health":"ok"}}',
    );
    await _pump();
    expect(first, hasLength(1), reason: 'unsubscribed listener stays quiet');
    expect(second, hasLength(2), reason: 'other listener keeps receiving');

    fake.receive(
      '{"type":"event","topic":"token.delta","data":{"session_id":42}}',
    );
    fake.receive(
      '{"type":"event","topic":"presence.changed","data":'
      '{"subject":"actor","state":"active","seq":1,"ts_ms":123}}',
    );
    await _pump();
    expect(second[2].data['session_id'], 42);
    expect(presence.single.subject, 'actor');
    unsubscribeThrowing();
  });

  test('a transport failure before auth retries on a fresh socket', () async {
    final transports = <ScriptedTransport>[];
    final retried = Completer<void>();
    final client = DaemonClient(
      transportFactory: () {
        final transport = ScriptedTransport(
          connectError: transports.isEmpty ? const TransportClosed() : null,
        );
        transports.add(transport);
        if (transports.length == 2 && !retried.isCompleted) {
          retried.complete();
        }
        return transport;
      },
      reconnectPolicy: const ReconnectPolicy(
        initialDelay: Duration(milliseconds: 10),
        jitterRatio: 0,
      ),
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    await client.connect(const ConnectionSettings(authToken: 'tok'));
    await retried.future.timeout(const Duration(seconds: 2));
    // The factory fires before _open attaches listeners and sends auth.
    await _pump();

    expect(transports, hasLength(2), reason: 'pre-auth transport errors retry');
    final fresh = transports.last;
    fresh.receive('{"type":"auth","ok":true}');
    await _pump();
    final probe = jsonDecode(fresh.sent[1]) as Map<String, dynamic>;
    fresh.receive(
      jsonEncode(<String, dynamic>{
        'type': 'rpc',
        'action': 'core.status',
        'ok': true,
        'data': _healthyCore,
        'id': probe['id'],
      }),
    );
    await _pump();
    expect(client.snapshot.state, DaemonConnectionState.connected);
  });

  test('an auth rejection before auth is terminal and not retried', () async {
    var opened = 0;
    final fake = ScriptedTransport();
    final client = DaemonClient(
      transportFactory: () {
        opened++;
        return fake;
      },
      reconnectPolicy: const ReconnectPolicy(
        initialDelay: Duration(milliseconds: 10),
        jitterRatio: 0,
      ),
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'bad'),
    );
    await _pump();
    fake.receive(
      '{"type":"error","error":{"code":"invalid_token","message":"invalid token"}}',
    );
    await connecting;
    await Future<void>.delayed(const Duration(milliseconds: 40));

    expect(opened, 1, reason: 'a bad token is not retried');
    expect(client.snapshot.state, DaemonConnectionState.failed);
    expect(client.snapshot.error?.code, 'invalid_token');
  });

  test('a successful re-auth resets the reconnect budget', () async {
    final transports = <FakeTransport>[];
    final client = DaemonClient(
      transportFactory: () {
        final transport = FakeTransport();
        transports.add(transport);
        return transport;
      },
      reconnectPolicy: const ReconnectPolicy(
        initialDelay: Duration(milliseconds: 10),
        maxAttempts: 2,
        jitterRatio: 0,
      ),
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    addTearDown(client.dispose);

    Future<void> handshake(FakeTransport transport) async {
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
      await _pump();
    }

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    await handshake(transports.single);
    await connecting;

    // Each drop+reconnect round-trips through a full auth handshake. With
    // maxAttempts: 2 a cumulative (never-reset) counter would exhaust the
    // budget after two reconnects and park the client in `failed`.
    for (var cycle = 0; cycle < 3; cycle++) {
      final before = transports.length;
      transports.last.fail(const TransportClosed());
      await Future<void>.delayed(const Duration(milliseconds: 60));
      expect(
        transports,
        hasLength(before + 1),
        reason: 'cycle $cycle must schedule a fresh socket after auth reset',
      );
      await handshake(transports.last);
      expect(client.snapshot.state, DaemonConnectionState.connected);
    }
  });

  test('session lifecycle verbs send fixed payloads and decode replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    // sessions.fork sends {session_id, at_index?} and reads {session_id}.
    final forking = client.sessionsFork('s1', atIndex: 3);
    final forkRequest = lastRequest(fake);
    expect(forkRequest['action'], 'sessions.fork');
    expect(forkRequest['payload'], <String, dynamic>{
      'session_id': 's1',
      'at_index': 3,
    });
    reply(fake, forkRequest, <String, dynamic>{'session_id': 's1-fork'});
    expect(await forking, 's1-fork');

    // at_index omitted is not sent, matching the daemon's optional contract.
    final forkingWhole = client.sessionsFork('s1');
    final forkWholeRequest = lastRequest(fake);
    expect(forkWholeRequest['payload'], <String, dynamic>{'session_id': 's1'});
    reply(fake, forkWholeRequest, <String, dynamic>{'session_id': 's1-fork2'});
    expect(await forkingWhole, 's1-fork2');

    // sessions.activate sends {session_id} and reads {ok, session_id}.
    final activating = client.sessionsActivate('s2');
    final activateRequest = lastRequest(fake);
    expect(activateRequest['action'], 'sessions.activate');
    expect(activateRequest['payload'], <String, dynamic>{'session_id': 's2'});
    reply(fake, activateRequest, <String, dynamic>{
      'ok': true,
      'session_id': 's2',
    });
    expect(await activating, 's2');

    // sessions.universe.set sends both ids and reads back the universe id.
    final retagging = client.sessionsUniverseSet('s1', 'uni-7');
    final universeRequest = lastRequest(fake);
    expect(universeRequest['action'], 'sessions.universe.set');
    expect(universeRequest['payload'], <String, dynamic>{
      'session_id': 's1',
      'universe_id': 'uni-7',
    });
    reply(fake, universeRequest, <String, dynamic>{
      'ok': true,
      'session_id': 's1',
      'universe_id': 'uni-7',
    });
    expect(await retagging, 'uni-7');
  });
  test('sessions auto-title decodes the applied title', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final titling = client.autoTitle('s1');
    final titleRequest = lastRequest(fake);
    expect(titleRequest['action'], 'sessions.auto_title');
    expect(titleRequest['payload'], <String, dynamic>{'session_id': 's1'});
    reply(fake, titleRequest, <String, dynamic>{
      'ok': true,
      'session_id': 's1',
      'title': 'hello world',
    });
    expect(await titling, 'hello world');
  });

  test('mcp test and tool-call verbs send transports and decode replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    // mcp.test forwards the transport target and reads {ok, toolCount}.
    final testing = client.mcpTest(command: 'node', args: <String>['srv.js']);
    final testRequest = lastRequest(fake);
    expect(testRequest['action'], 'mcp.test');
    expect(testRequest['payload'], <String, dynamic>{
      'command': 'node',
      'args': <String>['srv.js'],
    });
    reply(fake, testRequest, <String, dynamic>{'ok': true, 'toolCount': 4});
    expect(await testing, 4);

    // mcp.tools_call sends {tool, arguments, ...transport} and decodes the
    // flattened result plus the typed content array and error flag.
    final calling = client.mcpToolsCall(
      tool: 'echo',
      arguments: <String, dynamic>{'text': 'hi'},
      command: 'node',
      args: <String>['srv.js'],
    );
    final callRequest = lastRequest(fake);
    expect(callRequest['action'], 'mcp.tools_call');
    expect(callRequest['payload'], <String, dynamic>{
      'tool': 'echo',
      'arguments': <String, dynamic>{'text': 'hi'},
      'command': 'node',
      'args': <String>['srv.js'],
    });
    reply(fake, callRequest, <String, dynamic>{
      'text': 'hi',
      'content': <Map<String, dynamic>>[
        <String, dynamic>{'type': 'text', 'text': 'hi'},
      ],
      'structuredContent': null,
      'isError': false,
    });
    final result = await calling;
    expect(result.text, 'hi');
    expect(result.content, hasLength(1));
    expect(result.isError, isFalse);
  });

  test('discord lifecycle verbs are token-free and decode their replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    // discord.status reads {running, has_token} with no request payload.
    final status = client.discordStatus();
    final statusRequest = lastRequest(fake);
    expect(statusRequest['action'], 'discord.status');
    reply(fake, statusRequest, <String, dynamic>{
      'running': true,
      'has_token': true,
    });
    final decoded = await status;
    expect(decoded.running, isTrue);
    expect(decoded.hasToken, isTrue);

    // discord.start / discord.stop send no token and read {ok: true}.
    final starting = client.discordStart();
    final startRequest = lastRequest(fake);
    expect(startRequest['action'], 'discord.start');
    reply(fake, startRequest, <String, dynamic>{'ok': true});
    expect(await starting, isTrue);

    final stopping = client.discordStop();
    final stopRequest = lastRequest(fake);
    expect(stopRequest['action'], 'discord.stop');
    reply(fake, stopRequest, <String, dynamic>{'ok': true});
    expect(await stopping, isTrue);
  });

  test('cardsOutfitsSet sends id and outfits and decodes the applied array', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final outfits = <Map<String, dynamic>>[
      <String, dynamic>{'id': 'default', 'name': 'Default'},
    ];
    final setting = client.cardsOutfitsSet('c1', outfits);
    final request = lastRequest(fake);
    expect(request['action'], 'cards.outfits.set');
    expect(request['payload'], <String, dynamic>{
      'id': 'c1',
      'outfits': outfits,
    });
    reply(fake, request, <String, dynamic>{
      'id': 'c1',
      'outfits': outfits,
    });
    expect(await setting, outfits);
  });

  test('wave-2 daemon verbs send and decode', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    {
      final pending = client.stmmRebuildToday();
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.rebuild_today');
      expect(request['payload'], <String, dynamic>{});
      reply(fake, request, <String, dynamic>{
        'created': 1,
        'updated': 2,
        'skipped': 3,
        'pruned': 4,
      });
      final r = await pending;
      expect(r.created, 1);
      expect(r.updated, 2);
      expect(r.skipped, 3);
      expect(r.pruned, 4);
    }
    {
      final pending = client.stmmEnsureYesterday();
      final request = lastRequest(fake);
      expect(request['action'], 'stmm.ensure_yesterday');
      expect(request['payload'], <String, dynamic>{});
      reply(fake, request, <String, dynamic>{'created': true});
      expect(await pending, true);
    }
    {
      final pending = client.datingSimGet('char-1');
      final request = lastRequest(fake);
      expect(request['action'], 'dating_sim.get');
      expect(request['payload'], <String, dynamic>{'character_id': 'char-1'});
      reply(fake, request, <String, dynamic>{'state_json': '{"x":1}'});
      expect(await pending, '{"x":1}');
    }
    {
      final pending = client.datingSimSet('char-1', '{"x":1}');
      final request = lastRequest(fake);
      expect(request['action'], 'dating_sim.set');
      expect(request['payload'], <String, dynamic>{
        'character_id': 'char-1',
        'state_json': '{"x":1}',
      });
      reply(fake, request, <String, dynamic>{'ok': true});
      expect(await pending, true);
    }
  });

  test('chatSend keeps camelCase wire keys and decodes the ack', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final persona = <String, dynamic>{'systemPrompt': 'be kind'};
    final attachments = <Map<String, dynamic>>[
      <String, dynamic>{'mimeType': 'image/png', 'data': 'AA==', 'url': 'u'},
    ];
    final pending = client.chatSend(
      sessionId: 's1',
      content: 'hi',
      persona: persona,
      attachments: attachments,
    );
    final request = lastRequest(fake);
    expect(request['action'], 'chat.send');
    expect(request['payload'], <String, dynamic>{
      'sessionId': 's1',
      'content': 'hi',
      'genUi': true,
      'persona': persona,
      'attachments': attachments,
    });
    reply(fake, request, <String, dynamic>{
      'sessionId': 's1',
      'messageId': 'm-1',
      'accepted': true,
    });
    final ack = await pending;
    expect(ack.sessionId, 's1');
    expect(ack.messageId, 'm-1');

    final bad = client.chatSend(sessionId: '', content: 'hi');
    final badRequest = lastRequest(fake);
    expect(badRequest['payload'], <String, dynamic>{
      'sessionId': '',
      'content': 'hi',
      'genUi': true,
    });
    reply(fake, badRequest, 'not-an-object');
    await expectLater(
      bad,
      throwsA(
        isA<DaemonClientException>().having(
          (e) => e.message,
          'message',
          'Malformed chat.send reply.',
        ),
      ),
    );
  });

  test('sessionsImport and runtimeStatus decode typed replies', () async {
    final (client, fake) = await connectedClient();
    addTearDown(client.dispose);

    final importing = client.sessionsImport('{"x":1}\n');
    final importRequest = lastRequest(fake);
    expect(importRequest['action'], 'sessions.import');
    expect(importRequest['payload'], <String, dynamic>{'jsonl': '{"x":1}\n'});
    reply(fake, importRequest, <String, dynamic>{
      'status': 'conflict',
      'revision': 1700000000123,
    });
    final imported = await importing;
    expect(imported.status, 'conflict');
    expect(imported.revision, 1700000000123);

    final probing = client.runtimeStatus();
    final statusRequest = lastRequest(fake);
    expect(statusRequest['action'], 'runtime.status');
    reply(fake, statusRequest, <String, dynamic>{
      'app': 'anima-daemon',
      'version': '0.1.0',
      'pid': 42,
      'uptimeSeconds': 9,
      'protocol': 'airi-channel/1',
    });
    final runtime = await probing;
    expect(runtime.app, 'anima-daemon');
    expect(runtime.version, '0.1.0');
    expect(runtime.pid, 42);
    expect(runtime.uptimeSeconds, 9);
    expect(runtime.protocol, 'airi-channel/1');
  });
}
