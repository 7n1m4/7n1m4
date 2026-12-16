// SPDX-License-Identifier: MIT

// TDD coverage for DaemonClient branches not exercised by
// daemon_client_test.dart: URI parsing, pong/heartbeat/unknown frames,
// failed-reply promotion, non-Map reply guards, and disconnect idempotence.
// In-memory transport only: no socket, no daemon, no wall-clock waits
// beyond zero-duration event-loop turns to flush async delivery.

import 'dart:async';
import 'dart:convert';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';

import '../support/fakes.dart';

const Map<String, dynamic> _healthyCore = <String, dynamic>{
  'app': 'anima-daemon',
  'version': '0.1.0',
  'coreAvailable': true,
  'storeAvailable': true,
  'storeHealth': 'ok',
  'protocol': 'airi-channel/1',
  'sessionCount': 3,
  'messageCount': 12,
};

/// ScriptedTransport plus endpoint capture and a closable message stream
/// (for the TransportClosed onDone path). Frames are delivered through
/// [receiveFrame] into the stream the client actually listens to.
class _Transport extends ScriptedTransport {
  Uri? endpoint;
  final StreamController<String> _ctrl =
      StreamController<String>.broadcast();
  bool _ctrlClosed = false;

  @override
  Stream<String> get messages => _ctrl.stream;

  @override
  Future<void> connect(Uri endpoint) async {
    this.endpoint = endpoint;
    await super.connect(endpoint);
  }

  void receiveFrame(String frame) {
    if (!_ctrlClosed) _ctrl.add(frame);
  }

  void closeMessages() {
    if (_ctrlClosed) return;
    _ctrlClosed = true;
    _ctrl.close();
  }

  @override
  void dispose() {
    closeMessages();
    super.dispose();
  }
}

Future<void> _pump() async {
  await Future<void>.delayed(Duration.zero);
  await Future<void>.delayed(Duration.zero);
}

DaemonClient _clientFor(_Transport t) => DaemonClient(
  transportFactory: () => t,
  authTimeout: const Duration(seconds: 2),
  rpcTimeout: const Duration(seconds: 2),
  heartbeatInterval: const Duration(hours: 1),
  reconnectPolicy: const ReconnectPolicy(maxAttempts: 0, jitterRatio: 0),
);

void _track(DaemonClient client) {
  addTearDown(() async {
    await client.disconnect();
    client.dispose();
    await _pump();
  });
}

Map<String, dynamic> _decode(String frame) =>
    jsonDecode(frame) as Map<String, dynamic>;

Map<String, dynamic> _lastPayload(_Transport t, String action) {
  for (final frame in t.sent.reversed) {
    final decoded = _decode(frame);
    if (decoded['action'] == action) {
      final payload = decoded['payload'];
      return payload is Map<String, dynamic>
          ? payload
          : <String, dynamic>{};
    }
  }
  fail('no sent frame for $action');
}

void _reply(
  _Transport t,
  String action, {
  bool ok = true,
  Object? data,
  Map<String, dynamic>? error,
}) {
  Map<String, dynamic>? found;
  for (final frame in t.sent.reversed) {
    final decoded = _decode(frame);
    if (decoded['action'] == action) {
      found = decoded;
      break;
    }
  }
  expect(found, isNotNull, reason: 'no sent frame for $action');
  t.receiveFrame(
    jsonEncode(<String, dynamic>{
      'type': 'rpc',
      'action': action,
      'ok': ok,
      if (data != null) 'data': data,
      if (error != null) 'error': error,
      'id': found!['id'],
    }),
  );
}

Matcher _throwsDaemon({
  required DaemonFailureKind kind,
  required String message,
  String? code,
}) => throwsA(
  isA<DaemonClientException>()
      .having((e) => e.kind, 'kind', kind)
      .having((e) => e.message, 'message', message)
      .having((e) => e.code, 'code', code),
);

/// Drives a client through auth + healthy core.status + topic subscribes.
Future<DaemonClient> _connectedClient(
  _Transport t, {
  String? uri,
  String token = 'tok',
  ConnectionSettings? settings,
}) async {
  final client = _clientFor(t);
  _track(client);
  final connecting = uri != null
      ? client.connectUri(uri, token)
      : client.connect(settings ?? ConnectionSettings(authToken: token));
  await _pump();
  expect(t.endpoint, isNotNull);
  t.receiveFrame('{"type":"auth","ok":true}');
  await _pump();
  _reply(t, 'core.status', data: _healthyCore);
  await connecting;
  await _pump();
  for (final frame in List<String>.of(t.sent)) {
    final decoded = _decode(frame);
    if (decoded['action'] == 'event.subscribe') {
      t.receiveFrame(
        jsonEncode(<String, dynamic>{
          'type': 'rpc',
          'action': 'event.subscribe',
          'ok': true,
          'data': <String, dynamic>{},
          'id': decoded['id'],
        }),
      );
    }
  }
  await _pump();
  expect(client.snapshot.state, DaemonConnectionState.connected);
  expect(client.snapshot.core?.app, 'anima-daemon');
  return client;
}

void main() {
  test('connectUri applies explicit scheme, host, port and path', () async {
    final t = _Transport();
    final client = await _connectedClient(
      t,
      uri: 'wss://lan.example:7000/custom',
      token: 'tok-uri',
    );

    expect(t.endpoint.toString(), 'wss://lan.example:7000/custom');
    expect(client.snapshot.host, 'lan.example');
    expect(_decode(t.sent.first), <String, dynamic>{
      'type': 'auth',
      'authToken': 'tok-uri',
    });
  });

  test('connectUri fills defaults for an empty URI', () async {
    final t = _Transport();
    await _connectedClient(t, uri: '', token: 'tok-default');

    expect(t.endpoint.toString(), 'ws://127.0.0.1:6121/ws');
    expect(_decode(t.sent.first)['authToken'], 'tok-default');
  });

  test('invalid settings and fromUri inputs are rejected before any socket', () async {
    var factoryCalls = 0;
    final t = _Transport();
    addTearDown(t.dispose);
    final client = DaemonClient(
      transportFactory: () {
        factoryCalls++;
        return t;
      },
      authTimeout: const Duration(seconds: 2),
      rpcTimeout: const Duration(seconds: 2),
    );
    _track(client);

    await expectLater(
      client.connect(const ConnectionSettings(authToken: '   ')),
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Auth token is required to connect.',
      ),
    );
    expect(factoryCalls, 0);
    expect(t.sent, isEmpty);
    expect(client.snapshot.state, DaemonConnectionState.disconnected);

    await expectLater(
      DaemonClient.fromUri('ftp://127.0.0.1:6121/ws', 'tok'),
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Scheme must be ws or wss.',
      ),
    );
  });

  test('pong, heartbeat, unknown and malformed frames are ignored while connected', () async {
    final t = _Transport();
    final client = await _connectedClient(t);
    final coreBefore = client.snapshot.core;
    final sentBefore = t.sent.length;

    t.receiveFrame('{"type":"pong"}');
    t.receiveFrame('{"type":"transport:connection:heartbeat"}');
    t.receiveFrame('{"type":"mystery","data":{}}');
    t.receiveFrame('this is not json');
    t.receiveFrame('[1,2,3]');
    t.receiveFrame(
      '{"type":"rpc","action":"runtime.status","ok":true,"id":"not-an-int"}',
    );
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.connected);
    expect(client.snapshot.core, same(coreBefore));
    expect(client.snapshot.error, isNull);
    expect(t.sent, hasLength(sentBefore));

    // The client is not wedged: a normal call still completes afterwards.
    final pending = client.runtimeStatus();
    await _pump();
    _reply(
      t,
      'runtime.status',
      data: <String, dynamic>{
        'app': 'anima-daemon',
        'version': '0.1.0',
        'pid': 9,
        'uptimeSeconds': 3,
        'protocol': 'airi-channel/1',
      },
    );
    final result = await pending;
    expect(result.app, 'anima-daemon');
    expect(result.pid, 9);
    expect(result.uptimeSeconds, 3);
  });

  test('error frame while authenticated fails the pending RPC and stamps the snapshot', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final pending = client.call('runtime.ping');
    final assertion = expectLater(
      pending,
      _throwsDaemon(
        kind: DaemonFailureKind.rpc,
        message: 'boom happened',
        code: 'boom_code',
      ),
    );
    await _pump();
    t.receiveFrame(
      '{"type":"error","error":{"code":"boom_code","message":"boom happened"}}',
    );
    await assertion;
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.connected);
    expect(client.snapshot.error?.kind, DaemonFailureKind.rpc);
    expect(client.snapshot.error?.code, 'boom_code');
    expect(client.snapshot.error?.message, 'boom happened');
  });

  test('failed core.status probe surfaces an rpc error but keeps the connection', () async {
    final t = _Transport();
    final client = _clientFor(t);
    _track(client);

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    t.receiveFrame('{"type":"auth","ok":true}');
    await _pump();
    _reply(
      t,
      'core.status',
      ok: false,
      error: <String, dynamic>{
        'code': 'core_down',
        'message': 'core unavailable',
      },
    );
    await connecting;
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.connected);
    expect(client.snapshot.core, isNull);
    expect(client.snapshot.error?.kind, DaemonFailureKind.rpc);
    expect(client.snapshot.error?.code, 'core_down');
    expect(client.snapshot.error?.message, 'core unavailable');
    // Subscriptions still ran after the degraded probe.
    expect(
      t.sent
          .map(_decode)
          .where((frame) => frame['action'] == 'event.subscribe'),
      hasLength(5),
    );
  });

  test('non-Map core.status data surfaces a protocol error but keeps the connection', () async {
    final t = _Transport();
    final client = _clientFor(t);
    _track(client);

    final connecting = client.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    t.receiveFrame('{"type":"auth","ok":true}');
    await _pump();
    _reply(t, 'core.status', data: <String>['oops']);
    await connecting;
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.connected);
    expect(client.snapshot.core, isNull);
    expect(client.snapshot.error?.kind, DaemonFailureKind.protocol);
    expect(
      client.snapshot.error?.message,
      'core.status reply did not contain an object payload.',
    );
  });

  test('runtimeStatus promotes failed replies with exact code, message and fallback', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final withError = client.runtimeStatus();
    final withErrorAssertion = expectLater(
      withError,
      _throwsDaemon(
        kind: DaemonFailureKind.rpc,
        message: 'runtime is down',
        code: 'rt_down',
      ),
    );
    await _pump();
    _reply(
      t,
      'runtime.status',
      ok: false,
      error: <String, dynamic>{'code': 'rt_down', 'message': 'runtime is down'},
    );
    await withErrorAssertion;

    final withoutError = client.runtimeStatus();
    final withoutErrorAssertion = expectLater(
      withoutError,
      _throwsDaemon(
        kind: DaemonFailureKind.rpc,
        message: 'runtime.status failed.',
      ),
    );
    await _pump();
    _reply(t, 'runtime.status', ok: false);
    await withoutErrorAssertion;
  });

  test('transport error string fails the pending RPC with a transport exception', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final pending = client.call('runtime.ping');
    final assertion = expectLater(
      pending,
      _throwsDaemon(
        kind: DaemonFailureKind.transport,
        message: 'Transport error: boom',
      ),
    );
    await _pump();
    t.fail('boom');
    await assertion;
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.failed);
    expect(client.snapshot.error?.kind, DaemonFailureKind.transport);
    expect(client.snapshot.error?.message, 'Transport error: boom');
  });

  test('closing the transport message stream fails pending RPCs as closed', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final pending = client.call('runtime.ping');
    final assertion = expectLater(
      pending,
      _throwsDaemon(
        kind: DaemonFailureKind.transport,
        message: 'Gateway connection closed.',
      ),
    );
    await _pump();
    t.closeMessages();
    await assertion;
    await _pump();

    expect(client.snapshot.state, DaemonConnectionState.failed);
    expect(client.snapshot.error?.message, 'Gateway connection closed.');
  });

  test('auth-phase exits: pre-auth rpc signal fails terminally; disconnect during auth stays disconnected', () async {
    // Pre-auth non-transport signal: terminal failed, no reconnect attempt.
    final t1 = _Transport();
    final client1 = _clientFor(t1);
    _track(client1);
    final connecting1 = client1.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    expect(t1.sent, hasLength(1));
    t1.fail(
      const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'preauth rejected',
        code: 'pre_rpc',
      ),
    );
    await connecting1;
    await _pump();
    expect(client1.snapshot.state, DaemonConnectionState.failed);
    expect(client1.snapshot.error?.kind, DaemonFailureKind.rpc);
    expect(client1.snapshot.error?.code, 'pre_rpc');
    expect(client1.snapshot.error?.message, 'preauth rejected');

    // Disconnect while auth is pending: the late auth outcome is dropped.
    final t2 = _Transport();
    final client2 = _clientFor(t2);
    _track(client2);
    final connecting2 = client2.connect(
      const ConnectionSettings(authToken: 'tok'),
    );
    await _pump();
    expect(client2.snapshot.state, DaemonConnectionState.authenticating);
    await client2.disconnect();
    await connecting2;
    await _pump();
    expect(client2.snapshot.state, DaemonConnectionState.disconnected);
    expect(client2.snapshot.error, isNull);
    expect(t2.connected, isFalse);
    expect(t2.sent, hasLength(1));
  });

  test('disconnect is idempotent for connected and never-connected clients', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    await client.disconnect();
    expect(client.snapshot.state, DaemonConnectionState.disconnected);
    expect(client.snapshot.core, isNull);
    expect(client.snapshot.host, isNull);
    expect(client.snapshot.error, isNull);
    expect(t.connected, isFalse);

    await client.disconnect();
    expect(client.snapshot.state, DaemonConnectionState.disconnected);

    await expectLater(
      client.call('runtime.ping'),
      _throwsDaemon(
        kind: DaemonFailureKind.notConnected,
        message: 'Not connected to the daemon.',
      ),
    );

    final freshTransport = _Transport();
    final fresh = _clientFor(freshTransport);
    _track(fresh);
    await fresh.disconnect();
    await fresh.disconnect();
    expect(fresh.snapshot.state, DaemonConnectionState.disconnected);
    expect(freshTransport.sent, isEmpty);
  });

  test('datingSimGenerateNarrative forwards universeId and omits absent optionals', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final pending = client.datingSimGenerateNarrative(
      characterId: 'c1',
      universeId: 'u1',
      context: 'ctx',
      mood: 0.5,
    );
    await _pump();
    expect(_lastPayload(t, 'dating_sim.generate_narrative'), <String, dynamic>{
      'context': 'ctx',
      'characterId': 'c1',
      'universeId': 'u1',
      'mood': 0.5,
    });
    _reply(
      t,
      'dating_sim.generate_narrative',
      data: <String, dynamic>{
        'subtitle': 'Under the rain',
        'choices': <String>['a', 'b'],
        'providerId': 'prov',
        'model': 'mod',
      },
    );
    final result = await pending;
    expect(result.subtitle, 'Under the rain');
    expect(result.choices, <String>['a', 'b']);
    expect(result.providerId, 'prov');
    expect(result.model, 'mod');
  });

  test('stmm rebuild counts accept num values and default non-numeric ones to zero', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final rebuild = client.stmmRebuild();
    await _pump();
    expect(_lastPayload(t, 'stmm.rebuild'), isEmpty);
    _reply(
      t,
      'stmm.rebuild',
      data: <String, dynamic>{
        'created': 2.0,
        'updated': 3,
        'skipped': 'x',
        'pruned': 1.5,
      },
    );
    final rebuildResult = await rebuild;
    expect(rebuildResult.created, 2);
    expect(rebuildResult.updated, 3);
    expect(rebuildResult.skipped, 0);
    expect(rebuildResult.pruned, 1);

    final today = client.stmmRebuildToday();
    await _pump();
    _reply(
      t,
      'stmm.rebuild_today',
      data: <String, dynamic>{
        'created': 1,
        'updated': 2.0,
        'skipped': 4,
        'pruned': 0,
      },
    );
    final todayResult = await today;
    expect(todayResult.created, 1);
    expect(todayResult.updated, 2);
    expect(todayResult.skipped, 4);
    expect(todayResult.pruned, 0);
  });

  test('settingsGet returns empty for non-Map data and malformed JSON strings', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final nonMap = client.settingsGet('theme');
    await _pump();
    _reply(t, 'settings.get', data: 'plain-string');
    expect(await nonMap, isEmpty);

    final malformed = client.settingsGet('theme');
    await _pump();
    _reply(
      t,
      'settings.get',
      data: <String, dynamic>{'settings': '{broken'},
    );
    expect(await malformed, isEmpty);

    final valid = client.settingsGet('theme');
    await _pump();
    _reply(
      t,
      'settings.get',
      data: <String, dynamic>{'settings': '{"seed":"abc"}'},
    );
    expect(await valid, <String, dynamic>{'seed': 'abc'});
  });

  test('journal payloads forward embeddings via canonical and deprecated alias keys', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final append = client.journalAppend(
      'hello',
      embedding: <double>[0.25, 0.5],
      characterId: 'c1',
    );
    await _pump();
    expect(_lastPayload(t, 'journal.append'), <String, dynamic>{
      'content': 'hello',
      'kind': 'note',
      'embedding': <double>[0.25, 0.5],
      'character_id': 'c1',
    });
    _reply(t, 'journal.append', data: <String, dynamic>{'id': 'j42'});
    expect(await append, 'j42');

    final search = client.journalSearch(
      query: 'rain',
      embedding: <double>[1.0, 2.0], // ignore: deprecated_member_use
    );
    await _pump();
    expect(_lastPayload(t, 'journal.search'), <String, dynamic>{
      'query': 'rain',
      'limit': 50,
      'queryEmbedding': <double>[1.0, 2.0],
    });
    _reply(
      t,
      'journal.search',
      data: <String, dynamic>{
        'entries': <Map<String, dynamic>>[
          <String, dynamic>{'id': 'j42', 'content': 'hello'},
        ],
      },
    );
    final entries = await search;
    expect(entries, hasLength(1));
    expect(entries.single['content'], 'hello');
  });

  test('vaultArchiveInspect rejects invalid companionNames and createdAt fields', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final badNames = client.vaultArchiveInspect('zip64');
    final badNamesAssertion = expectLater(
      badNames,
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid companionNames in vault.archive.inspect reply.',
      ),
    );
    await _pump();
    _reply(
      t,
      'vault.archive.inspect',
      data: <String, dynamic>{'companionNames': 'oops'},
    );
    await badNamesAssertion;

    final badCreatedAt = client.vaultArchiveInspect('zip64');
    final badCreatedAtAssertion = expectLater(
      badCreatedAt,
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid createdAt in vault.archive.inspect reply.',
      ),
    );
    await _pump();
    _reply(
      t,
      'vault.archive.inspect',
      data: <String, dynamic>{
        'companionNames': <String>[],
        'createdAt': 'yesterday',
      },
    );
    await badCreatedAtAssertion;
  });

  test('sessionsMediaScrub rejects a non-String backupPath', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final pending = client.sessionsMediaScrub(createBackup: true);
    final assertion = expectLater(
      pending,
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid backupPath in sessions.media.scrub reply.',
      ),
    );
    await _pump();
    expect(_lastPayload(t, 'sessions.media.scrub'), <String, dynamic>{
      'createBackup': true,
    });
    _reply(
      t,
      'sessions.media.scrub',
      data: <String, dynamic>{'backupPath': 42},
    );
    await assertion;
  });

  test('speech and MCP payloads forward every optional key verbatim', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    final speech = client.speechSynthesize(
      providerId: 'p1',
      text: 'hi',
      voice: 'v',
      model: 'm',
      apiKey: 'k',
      baseUrl: 'https://x',
      speed: 1.25,
      pitch: 0.9,
      responseFormat: 'mp3',
      extra: <String, dynamic>{'lang': 'en'},
    );
    await _pump();
    expect(_lastPayload(t, 'speech.synthesize'), <String, dynamic>{
      'provider_id': 'p1',
      'text': 'hi',
      'voice': 'v',
      'model': 'm',
      'api_key': 'k',
      'base_url': 'https://x',
      'speed': 1.25,
      'pitch': 0.9,
      'response_format': 'mp3',
      'extra': <String, dynamic>{'lang': 'en'},
    });
    _reply(
      t,
      'speech.synthesize',
      data: <String, dynamic>{'audio': 'AA==', 'bytes': 2},
    );
    expect(await speech, <String, dynamic>{'audio': 'AA==', 'bytes': 2});

    final toolCall = client.mcpToolsCall(
      tool: 'search',
      arguments: <String, dynamic>{'q': 'rain'},
      env: <String, String>{'K': 'V'},
      url: 'https://mcp.example',
      token: 'mtok',
      transport: 'http',
    );
    await _pump();
    expect(_lastPayload(t, 'mcp.tools_call'), <String, dynamic>{
      'tool': 'search',
      'arguments': <String, dynamic>{'q': 'rain'},
      'env': <String, String>{'K': 'V'},
      'url': 'https://mcp.example',
      'token': 'mtok',
      'transport': 'http',
    });
    _reply(
      t,
      'mcp.tools_call',
      data: <String, dynamic>{
        'text': 'found',
        'content': <Map<String, dynamic>>[],
        'isError': false,
      },
    );
    final toolResult = await toolCall;
    expect(toolResult.text, 'found');
    expect(toolResult.content, isEmpty);
    expect(toolResult.isError, isFalse);

    final tested = client.mcpTest(
      env: <String, String>{'K': 'V'},
      url: 'https://mcp.example',
      token: 'mtok',
      transport: 'http',
    );
    await _pump();
    expect(_lastPayload(t, 'mcp.test'), <String, dynamic>{
      'env': <String, String>{'K': 'V'},
      'url': 'https://mcp.example',
      'token': 'mtok',
      'transport': 'http',
    });
    _reply(t, 'mcp.test', data: <String, dynamic>{'toolCount': 7});
    expect(await tested, 7);
  });

  test('reply validation: upsert defaults, ACP non-Map fallback, invalid typed fields', () async {
    final t = _Transport();
    final client = await _connectedClient(t);

    // stmmUpsert: non-List sourceSessionIds and non-num createdAt default.
    final upsert = client.stmmUpsert(<Map<String, dynamic>>[
      <String, dynamic>{
        'id': 'b1',
        'day': '2026-01-02',
        'content': 'summary',
        'tokenEstimate': 12.6,
        'createdAt': 'soon',
      },
    ]);
    await _pump();
    final blocks =
        _lastPayload(t, 'stmm.upsert')['blocks'] as List<dynamic>;
    expect(blocks.single, <String, dynamic>{
      'id': 'b1',
      'day': '2026-01-02',
      'content': 'summary',
      'tokenEstimate': 13,
      'sourceSessionIds': <String>[],
      'createdAt': 0,
    });
    _reply(t, 'stmm.upsert', data: <String, dynamic>{'upserted': 1});
    expect(await upsert, 1);

    // acpAnswerPermission: non-Map data falls back to reply.ok + inputs.
    final answer = client.acpAnswerPermission(
      requestId: 'r9',
      decision: 'allow_once',
    );
    await _pump();
    expect(_lastPayload(t, 'acp.answer_permission'), <String, dynamic>{
      'requestId': 'r9',
      'decision': 'allow_once',
    });
    _reply(t, 'acp.answer_permission', data: 'plain-string');
    final answerResult = await answer;
    expect(answerResult.ok, isTrue);
    expect(answerResult.requestId, 'r9');
    expect(answerResult.decision, 'allow_once');

    // Invalid bool field is a protocol error naming the reply action.
    final badBool = client.echoDelete('chip1');
    final badBoolAssertion = expectLater(
      badBool,
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid ok in echo.delete reply.',
      ),
    );
    await _pump();
    _reply(t, 'echo.delete', data: <String, dynamic>{'ok': 'yes'});
    await badBoolAssertion;

    // Invalid int field is a protocol error naming the reply action.
    final badInt = client.mcpTest(url: 'https://x');
    final badIntAssertion = expectLater(
      badInt,
      _throwsDaemon(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid toolCount in mcp.test reply.',
      ),
    );
    await _pump();
    _reply(t, 'mcp.test', data: <String, dynamic>{'toolCount': 'seven'});
    await badIntAssertion;
  });
}
