// SPDX-License-Identifier: MIT

// TRUE end-to-end interoperability proof: Flutter's real `DaemonClient`
// (`DirectWebSocketTransport`) speaking to the REAL compiled `anima-daemon`
// binary over a real TCP WebSocket (`ws://127.0.0.1:<ephemeral>/ws`).
//
// Zero mocks on the wire: an isolated per-run `TempDir` hosts a private
// `dbus-daemon --session`, a `server-channel/config.json` (deterministic
// UUIDv4 token, `allowActions` per test), and the daemon's XDG roots, so the
// host and sibling tests are untouched. A tiny in-process Dart `HttpServer`
// mocks OpenAI (`/v1/models` + streaming `/v1/chat/completions` with an ACT
// cue) on loopback only: zero internet, zero host pollution.
//
// Binary discovery: `ANIMA_DAEMON_BIN`, else `../../target/debug/anima-daemon`
// (relative to `apps/flutter`, the `flutter test` cwd), else
// `../../target/release/anima-daemon`. When neither the binary nor
// `dbus-daemon` exists (e.g. a Flutter-only CI container), the whole group is
// skipped with a descriptive message instead of failing.

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/providers_engine.dart';
import 'package:flutter_test/flutter_test.dart';

/// Deterministic test token, mirroring
/// `crates/anima-daemon/tests/common/mod.rs::DEFAULT_TEST_TOKEN`.
const String _kTestToken = '11111111-2222-4333-8444-555555555555';

String? _locateDaemonBinary() {
  final fromEnv = (Platform.environment['ANIMA_DAEMON_BIN'] ?? '').trim();
  if (fromEnv.isNotEmpty) {
    try {
      if (File(fromEnv).existsSync()) return File(fromEnv).absolute.path;
    } catch (_) {}
  }
  final candidates = <String>[
    '../../target/debug/anima-daemon',
    '../../target/release/anima-daemon',
  ];
  try {
    var dir = File.fromUri(Platform.script).parent;
    for (var i = 0; i < 6; i++) {
      candidates.add('${dir.path}/target/debug/anima-daemon');
      candidates.add('${dir.path}/target/release/anima-daemon');
      dir = dir.parent;
    }
  } catch (_) {
    // Platform.script is not a file URI under some runners; fall through to
    // cwd-relative candidates.
  }
  for (final candidate in candidates) {
    try {
      final file = File(candidate);
      if (file.existsSync()) return file.absolute.path;
    } catch (_) {}
  }
  return null;
}

bool _hasDbusDaemon() {
  final pathEnv = Platform.environment['PATH'] ?? '/usr/bin:/bin';
  for (final dir in pathEnv.split(':')) {
    if (dir.isEmpty) continue;
    try {
      if (File('$dir/dbus-daemon').existsSync()) return true;
    } catch (_) {}
  }
  return false;
}

Future<void> _eventually(
  bool Function() condition, {
  required String what,
  Duration timeout = const Duration(seconds: 30),
}) async {
  final deadline = DateTime.now().add(timeout);
  while (true) {
    if (condition()) return;
    if (!DateTime.now().isBefore(deadline)) {
      throw StateError('timed out waiting for $what');
    }
    await Future<void>.delayed(const Duration(milliseconds: 100));
  }
}

/// One isolated live `anima-daemon` + its private session `dbus-daemon`.
class _LiveDaemon {
  _LiveDaemon._(this._dir, this._dbus, this._daemon, this.port, this.token);

  final Directory _dir;
  final Process _dbus;
  final Process _daemon;
  final int port;
  final String token;

  String get wsUrl => 'ws://127.0.0.1:$port/ws';

  static Future<_LiveDaemon> start({
    required String binary,
    required bool allowActions,
    String token = _kTestToken,
  }) async {
    final dir = Directory.systemTemp.createTempSync('anima_xstack_');
    Process? dbus;
    Process? daemon;
    try {
      for (final sub in <String>[
        'data',
        'config',
        'cache',
        'runtime',
        'home',
        'server-channel',
      ]) {
        await Directory('${dir.path}/$sub').create(recursive: true);
      }
      await File('${dir.path}/server-channel/config.json').writeAsString(
        jsonEncode(<String, dynamic>{
          'hostname': '127.0.0.1',
          'authToken': token,
          'allowActions': allowActions,
        }),
      );

      // 1. Private session bus so the real binary owns its well-known name
      // with zero interference from the host session or sibling tests.
      final sockPath = '${dir.path}/dbus.sock';
      dbus = await Process.start('dbus-daemon', <String>[
        '--session',
        '--nofork',
        '--nopidfile',
        '--address=unix:path=$sockPath',
      ]);
      await _eventually(
        () => File(sockPath).existsSync(),
        what: 'private dbus socket at $sockPath',
        timeout: const Duration(seconds: 5),
      );

      // 2. Ephemeral loopback port, then the real compiled binary.
      final probe = await ServerSocket.bind(InternetAddress.loopbackIPv4, 0);
      final port = probe.port;
      await probe.close();

      final env = Map<String, String>.from(Platform.environment);
      env['DBUS_SESSION_BUS_ADDRESS'] = 'unix:path=$sockPath';
      env['DBUS_SYSTEM_BUS_ADDRESS'] =
          'unix:path=${dir.path}/no-system-bus.sock';
      env['XDG_DATA_HOME'] = '${dir.path}/data';
      env['XDG_CONFIG_HOME'] = '${dir.path}/config';
      env['XDG_CACHE_HOME'] = '${dir.path}/cache';
      env['XDG_RUNTIME_DIR'] = '${dir.path}/runtime';
      env['HOME'] = '${dir.path}/home';
      env['AIRI_SERVER_CHANNEL_CONFIG'] =
          '${dir.path}/server-channel/config.json';
      env['SERVER_CHANNEL_PORT'] = '$port';
      for (final key in <String>[
        'AIRI_SLINT_PROVIDER',
        'AIRI_SLINT_API_KEY',
        'AIRI_SLINT_BASE_URL',
        'AIRI_SLINT_MODEL',
        'AIRI_QT_BASE_URL',
        'AIRI_QT_API_KEY',
        'AIRI_QT_LLAMA_MODEL',
        'AIRI_QT_KOKORO_MODEL',
        'AIRI_QT_KOKORO_VOICES_DIR',
        'OPENAI_API_KEY',
        'ANTHROPIC_API_KEY',
        'GEMINI_API_KEY',
      ]) {
        env.remove(key);
      }

      final stderr = StringBuffer();
      daemon = await Process.start(binary, const <String>[], environment: env);
      daemon.stderr.transform(utf8.decoder).listen(stderr.write);
      daemon.stdout.listen((_) {});

      var exited = false;
      int? exitCode;
      daemon.exitCode.then((code) {
        exited = true;
        exitCode = code;
      });

      final deadline = DateTime.now().add(const Duration(seconds: 20));
      var open = false;
      Object? lastError;
      while (DateTime.now().isBefore(deadline) && !exited) {
        try {
          final socket = await Socket.connect(
            InternetAddress.loopbackIPv4,
            port,
            timeout: const Duration(milliseconds: 300),
          );
          socket.destroy();
          open = true;
          break;
        } catch (e) {
          lastError = e;
          await Future<void>.delayed(const Duration(milliseconds: 100));
        }
      }
      if (!open) {
        throw StateError(
          'anima-daemon ($binary) never accepted TCP on 127.0.0.1:$port '
          '(exited=$exited exitCode=$exitCode lastError=$lastError).\n'
          '--- daemon stderr ---\n$stderr',
        );
      }
      // The TCP listener is up before the WS route is fully armed; a beat
      // avoids a first-frame race on very fast hosts.
      await Future<void>.delayed(const Duration(milliseconds: 300));
      final ready = _LiveDaemon._(dir, dbus, daemon, port, token);
      dbus = null;
      daemon = null;
      return ready;
    } catch (_) {
      if (daemon != null) {
        try {
          daemon.kill(ProcessSignal.sigkill);
        } catch (_) {}
      }
      if (dbus != null) {
        try {
          dbus.kill(ProcessSignal.sigterm);
        } catch (_) {}
      }
      try {
        dir.deleteSync(recursive: true);
      } catch (_) {}
      rethrow;
    }
  }

  Future<void> close() async {
    try {
      _daemon.kill(ProcessSignal.sigterm);
    } catch (_) {}
    try {
      await _daemon.exitCode.timeout(const Duration(seconds: 5));
    } catch (_) {
      try {
        _daemon.kill(ProcessSignal.sigkill);
      } catch (_) {}
    }
    try {
      _dbus.kill(ProcessSignal.sigterm);
    } catch (_) {}
    try {
      await _dbus.exitCode.timeout(const Duration(seconds: 5));
    } catch (_) {
      try {
        _dbus.kill(ProcessSignal.sigkill);
      } catch (_) {}
    }
    try {
      _dir.deleteSync(recursive: true);
    } catch (_) {}
  }
}

/// Loopback OpenAI-compatible mock: `/v1/models` + streaming SSE
/// `/v1/chat/completions` mirroring
/// `crates/anima-daemon/tests/common/mod.rs::MockOpenAiServer`.
class _MockOpenAi {
  _MockOpenAi._(this._server, this._chunks, this._model);

  final HttpServer _server;
  final List<String> _chunks;
  final String _model;

  static Future<_MockOpenAi> start({
    required List<String> chunks,
    required String model,
  }) async {
    final server = await HttpServer.bind(InternetAddress.loopbackIPv4, 0);
    final mock = _MockOpenAi._(server, chunks, model);
    server.listen(mock._handle);
    return mock;
  }

  String get baseUrl => 'http://127.0.0.1:${_server.port}/v1';

  Future<void> close() => _server.close(force: true);

  void _json(HttpRequest request, int status, Map<String, dynamic> body) {
    request.response.statusCode = status;
    request.response.headers.contentType = ContentType.json;
    request.response.write(jsonEncode(body));
    unawaited(request.response.close());
  }

  Future<void> _handle(HttpRequest request) async {
    try {
      final path = request.uri.path;
      if (request.method == 'GET' &&
          (path == '/v1/models' || path == '/models')) {
        _json(request, HttpStatus.ok, <String, dynamic>{
          'object': 'list',
          'data': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': _model,
              'object': 'model',
              'owned_by': 'mock',
            },
          ],
        });
        return;
      }
      if (request.method == 'POST' &&
          (path == '/v1/chat/completions' || path == '/chat/completions')) {
        final raw = await utf8.decoder.bind(request).join();
        final isStream =
            (jsonDecode(raw) as Map<String, dynamic>)['stream'] == true;
        if (!isStream) {
          _json(request, HttpStatus.ok, <String, dynamic>{
            'id': 'chatcmpl-mock',
            'object': 'chat.completion',
            'choices': <Map<String, dynamic>>[
              <String, dynamic>{
                'index': 0,
                'message': <String, dynamic>{
                  'role': 'assistant',
                  'content': _chunks.join(),
                },
                'finish_reason': 'stop',
              },
            ],
          });
          return;
        }
        request.response.headers
          ..set('Content-Type', 'text/event-stream')
          ..set('Cache-Control', 'no-cache')
          ..set('Connection', 'close');
        for (final chunk in _chunks) {
          request.response.write(
            'data: ${jsonEncode(<String, dynamic>{
              'id': 'chatcmpl-mock',
              'object': 'chat.completion.chunk',
              'choices': <Map<String, dynamic>>[
                <String, dynamic>{
                  'index': 0,
                  'delta': <String, dynamic>{
                    'role': 'assistant',
                    'content': chunk,
                  },
                  'finish_reason': null,
                },
              ],
            })}\n\n',
          );
          await request.response.flush();
          await Future<void>.delayed(const Duration(milliseconds: 25));
        }
        request.response.write(
          'data: ${jsonEncode(<String, dynamic>{
            'id': 'chatcmpl-mock',
            'object': 'chat.completion.chunk',
            'choices': <Map<String, dynamic>>[
              <String, dynamic>{
                'index': 0,
                'delta': <String, dynamic>{},
                'finish_reason': 'stop',
              },
            ],
          })}\n\n',
        );
        request.response.write('data: [DONE]\n\n');
        await request.response.close();
        return;
      }
      _json(request, HttpStatus.notFound, <String, dynamic>{
        'error': <String, dynamic>{
          'message': 'unhandled mock route ${request.method} $path',
        },
      });
    } catch (_) {
      try {
        request.response.statusCode = HttpStatus.internalServerError;
        await request.response.close();
      } catch (_) {}
    }
  }
}

Future<DaemonClient> _connectLive(String wsUrl, String token) async {
  final uri = Uri.parse(wsUrl);
  final client = DaemonClient();
  await client.connect(
    ConnectionSettings(
      host: uri.host,
      port: uri.port,
      scheme: uri.scheme,
      path: uri.path,
      authToken: token,
    ),
  );
  await _eventually(
    () => client.snapshot.state == DaemonConnectionState.connected,
    what: 'live daemon auth on $wsUrl',
    timeout: const Duration(seconds: 15),
  );
  return client;
}

Map<String, dynamic> _hiyoriDocument(String name, String description) {
  return <String, dynamic>{
    'spec': 'chara_card_v2',
    'spec_version': '2.0',
    'data': <String, dynamic>{
      'name': name,
      'description': description,
      'extensions': <String, dynamic>{
        'airi': <String, dynamic>{
          'version': '1',
          'outfits': <dynamic>[],
        },
      },
    },
  };
}

void main() {
  final daemonBin = _locateDaemonBinary();
  final dbusOk = _hasDbusDaemon();
  final String? skipReason;
  if (daemonBin == null) {
    skipReason =
        'anima-daemon binary not found: set ANIMA_DAEMON_BIN or build '
        'with cargo build -p anima-daemon (looked in '
        '../../target/debug|release/anima-daemon relative to apps/flutter).';
  } else if (!dbusOk) {
    skipReason =
        'dbus-daemon not found on PATH: the live-binary harness needs a '
        'private session bus (it never touches the host session).';
  } else {
    skipReason = null;
  }

  group(
    'cross-stack live daemon (real DaemonClient <-> real anima-daemon)',
    skip: skipReason,
    () {
      late _LiveDaemon daemon;
      late _MockOpenAi mockAi;

      const chatChunks = <String>[
        'Hello ',
        'from the mock loopback! ',
        '<|ACT:emotion="joy",intensity="0.9"|>',
      ];

      setUpAll(() async {
        daemon = await _LiveDaemon.start(
          binary: daemonBin!,
          allowActions: true,
        );
        mockAi = await _MockOpenAi.start(
          chunks: chatChunks,
          model: 'mock-gpt-4o',
        );
      });

      tearDownAll(() async {
        await mockAi.close();
        await daemon.close();
      });

      test(
        'handshake, core status, settings partial merge, live event, H4 masking',
        timeout: const Timeout(Duration(minutes: 2)),
        () async {
          // Wrong token must fail the handshake cleanly, never connect.
          final bad = DaemonClient();
          addTearDown(bad.dispose);
          await bad.connect(
            ConnectionSettings(
              host: '127.0.0.1',
              port: daemon.port,
              scheme: 'ws',
              path: '/ws',
              authToken: 'wrong-token',
            ),
          );
          expect(bad.snapshot.state, DaemonConnectionState.failed);
          expect(bad.snapshot.error?.code, 'invalid_token');

          final client = await _connectLive(daemon.wsUrl, daemon.token);
          addTearDown(client.dispose);

          final core = await client.probeCoreStatus();
          expect(core.app, 'anima-daemon');
          expect(core.protocol, 'airi-channel/1');
          expect(core.isHealthy, isTrue);

          final discord = await client.discordStatus();
          expect(discord.running, isFalse);
          expect(discord.hasToken, isFalse);

          // DaemonClient auto-subscribes after auth, but re-assert the topic
          // explicitly so the settings.changed event cannot race the
          // fire-and-forget subscription of a fresh socket.
          final sectionEvents = client.call(
            'event.subscribe',
            payload: const <String, dynamic>{
              'topics': <String>['settings.changed'],
            },
          );
          expect((await sectionEvents).ok, isTrue);

          final changedSections = <String>[];
          addTearDown(
            client.onEvent((event) {
              if (event.topic == EventTopic.settingsChanged) {
                changedSections.add(
                  (event.data['section'] ?? '').toString(),
                );
              }
            }),
          );

          // Partial merge: write one key, siblings must survive.
          expect(
            await client.settingsSet(
              'captions',
              <String, dynamic>{'fontSize': 18},
            ),
            isTrue,
          );
          await _eventually(
            () => changedSections.contains('captions'),
            what: 'live settings.changed for captions',
          );
          final captions = await client.settingsGet('captions');
          expect(captions['enabled'], isTrue);
          expect(captions['fontSize'], 18);

          // A second partial write preserves the first key (real SQLite
          // partial-merge on the Rust side, not a whole-section replace).
          expect(
            await client.settingsSet(
              'captions',
              <String, dynamic>{'opacity': 50.0},
            ),
            isTrue,
          );
          await _eventually(
            () => changedSections.where((s) => s == 'captions').length >= 2,
            what: 'second live settings.changed for captions',
          );
          final captionsAgain = await client.settingsGet('captions');
          expect(captionsAgain['fontSize'], 18);
          expect(captionsAgain['opacity'], 50.0);

          // H4: secret-bearing mcp settings are masked on read.
          const mcpSecret = 'sk-mcp-super-secret-value-999';
          const mcpHeader = 'Bearer mcp-header-secret-777';
          expect(
            await client.settingsSet('mcp', <String, dynamic>{
              'demo': <String, dynamic>{
                'transport': 'stdio',
                'command': 'echo',
                'args': <String>['--token', mcpSecret],
                'env': <String, String>{'API_KEY': mcpSecret},
                'headers': <String, String>{'Authorization': mcpHeader},
                'enabled': true,
              },
            }),
            isTrue,
          );
          final mcp = await client.settingsGet('mcp');
          final mcpRaw = jsonEncode(mcp);
          expect(
            mcpRaw.contains(mcpSecret),
            isFalse,
            reason: 'settings.get(mcp) leaked a raw secret',
          );
          expect(
            mcpRaw.contains(mcpHeader),
            isFalse,
            reason: 'settings.get(mcp) leaked a raw header secret',
          );
          final demo = mcp['demo'] as Map<String, dynamic>;
          expect((demo['env'] as Map)['API_KEY'], '********');
          expect(
            (demo['headers'] as Map)['Authorization'],
            '********',
          );
          expect((demo['args'] as List)[1], '********');
        },
      );

      test(
        'cards CRUD, outfits, sessions and memory round-trip on real SQLite',
        timeout: const Timeout(Duration(minutes: 2)),
        () async {
          final client = await _connectLive(daemon.wsUrl, daemon.token);
          addTearDown(client.dispose);

          final starter = await client.onboardingCommitStarter(
            name: 'Starter Anima',
            document: _hiyoriDocument('Starter Anima', 'Starter companion'),
          );
          expect(starter.id, isNotEmpty);

          final created = await client.cardsCreate(
            name: 'Hiyori',
            document: _hiyoriDocument('Hiyori', 'Companion test card'),
          );
          expect(created.id, isNotEmpty);

          final listPage = await client.cardsListPage();
          final ids = listPage.items
              .map((card) => card['id'])
              .whereType<String>()
              .toSet();
          expect(ids, containsAll(<String>[starter.id, created.id]));

          final fetched =
              (await client.cardsGet(created.id))!['data'] as Map<String, dynamic>;
          expect(fetched['description'], 'Companion test card');

          final updated = await client.cardsUpdate(
            id: created.id,
            name: 'Hiyori Updated',
            document: _hiyoriDocument('Hiyori Updated', 'Updated description'),
          );
          expect(updated.updated, isTrue);
          final refetched =
              (await client.cardsGet(created.id))!['data'] as Map<String, dynamic>;
          expect(refetched['description'], 'Updated description');

          // Valid AiriOutfit schema: expressions is a weight map.
          final outfits = await client.cardsOutfitsSet(
            created.id,
            <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 'winter-coat',
                'name': 'Winter Coat',
                'defaultEnabled': true,
                'meshes': <String>['coat_mesh'],
                'expressions': <String, dynamic>{'warm_smile': 0.8},
              },
            ],
          );
          expect(outfits.single['id'], 'winter-coat');

          final sessionsPage = await client.sessionsListPage();
          expect(sessionsPage.items, isA<List<Map<String, dynamic>>>());

          const journalText =
              'Met Hiyori on the sunny xstack balcony, talking about verbs.';
          final journalId = await client.journalAppend(
            journalText,
            characterId: created.id,
          );
          expect(journalId, isNotEmpty);
          final hits = await client.journalSearch(
            query: 'xstack balcony',
            characterId: created.id,
          );
          expect(
            hits.map((entry) => entry['id']),
            contains(journalId),
          );

          expect(
            await client.echoUpsert(
              id: 'xstack-echo-1',
              characterId: created.id,
              chipJson: '{"label":"Balcony"}',
            ),
            isTrue,
          );
          final chips = await client.echoList(created.id);
          expect(chips.single.id, 'xstack-echo-1');

          final upserted = await client.stmmUpsert(
            <Map<String, dynamic>>[
              <String, dynamic>{
                'id': 'xstack-stmm-1',
                'day': '2026-12-16',
                'content': 'Talked about cross-stack verbs.',
                'tokenEstimate': 12,
                'sourceSessionIds': <String>[],
                'createdAt': 1700000000000,
              },
            ],
          );
          expect(upserted, 1);
          final summaries = await client.stmmList();
          expect(
            summaries.map((row) => row['id']),
            contains('xstack-stmm-1'),
          );

          final appended = await client.eventLogAppend(
            category: 'test',
            type: 'ping',
            source: 'xstack',
            textSummary: 'xstack contract event',
          );
          expect(appended['textSummary'], 'xstack contract event');
          final recent = await client.eventLogRecent();
          expect(
            recent.map((event) => event['textSummary']),
            contains('xstack contract event'),
          );

          final vault = await client.vaultStatus();
          expect(vault?['available'], isTrue);
        },
      );

      test(
        'providers plus real streaming chat (token.delta, emotion.tag, history)',
        timeout: const Timeout(Duration(minutes: 3)),
        () async {
          final client = await _connectLive(daemon.wsUrl, daemon.token);
          addTearDown(client.dispose);

          final savedId = await client.providersSave(<String, dynamic>{
            'id': 'openai-compatible',
            'kind': 'open-ai-compatible',
            'model': 'mock-gpt-4o',
            'baseUrl': mockAi.baseUrl,
            'apiKey': 'test-key',
            'enabled': true,
          });
          expect(savedId, 'openai-compatible');

          final rows = await client.providersList();
          final row = rows.firstWhere(
            (candidate) => candidate['id'] == 'openai-compatible',
          );
          expect(
            jsonEncode(row).contains('test-key'),
            isFalse,
            reason: 'providers.list leaked the API key',
          );

          final verdict = await client.providersValidate(
            definitionId: 'openai-compatible',
            force: true,
          );
          expect(verdict.valid, isTrue);
          expect(verdict.hasCredentials, isTrue);

          expect(
            await client.settingsSet('chat-provider', <String, dynamic>{
              'activeProvider': 'openai-compatible',
              'activeModel': 'mock-gpt-4o',
            }),
            isTrue,
          );

          // token.delta is auto-subscribed; emotion.tag is opt-in.
          expect(
            (await client.call(
              'event.subscribe',
              payload: const <String, dynamic>{
                'topics': <String>['token.delta', 'emotion.tag'],
              },
            ))
                .ok,
            isTrue,
          );
          final deltas = <GatewayEventFrame>[];
          final cues = <GatewayEventFrame>[];
          addTearDown(
            client.onEvent((event) {
              if (event.topic == EventTopic.tokenDelta) {
                deltas.add(event);
              } else if (event.topic == EventTopic.emotionTag) {
                cues.add(event);
              }
            }),
          );

          const sessionId = 'xstack-chat-1';
          final sent = await client.chatSend(
            sessionId: sessionId,
            content: 'Hello from Flutter!',
            genUi: false,
          );
          expect(sent.sessionId, sessionId);
          expect(sent.messageId, isNotEmpty);

          bool isOurs(GatewayEventFrame event) =>
              event.data['message_id'] == sent.messageId ||
              event.data['session_id'] == sessionId ||
              event.data['sessionId'] == sessionId;

          await _eventually(
            () =>
                deltas.any(
                  (d) =>
                      isOurs(d) &&
                      d.data['final'] != true &&
                      ((d.data['delta'] as String?) ?? '').isNotEmpty,
                ) &&
                deltas.any((d) => isOurs(d) && d.data['final'] == true),
            what: 'partial + terminal token.delta for $sessionId',
            timeout: const Duration(seconds: 60),
          );
          await _eventually(
            () => cues.any(
              (c) => isOurs(c) && c.data['tag'] == 'joy',
            ),
            what: 'emotion.tag(joy) for $sessionId',
            timeout: const Duration(seconds: 60),
          );

          final joy = cues.firstWhere((c) => c.data['tag'] == 'joy');
          expect(joy.data['kind'], 'emotion');

          final terminal = deltas.lastWhere(
            (d) => isOurs(d) && d.data['final'] == true,
          );
          expect(terminal.data['message_id'], sent.messageId);

          final history = await client.chatHistory(sessionId);
          expect(history.length, greaterThanOrEqualTo(2));
          expect(
            history.any(
              (message) =>
                  message['role'] == 'user' &&
                  ((message['content'] as String?) ?? '')
                      .contains('Hello from Flutter!'),
            ),
            isTrue,
          );
          final assistantTurns = history
              .where((message) => message['role'] == 'assistant')
              .toList();
          expect(assistantTurns, isNotEmpty);
          expect(
            (assistantTurns.last['content'] as String).contains('Hello'),
            isTrue,
          );
        },
      );

      test(
        'allowActions:false trust gate rejects writes, keeps reads',
        timeout: const Timeout(Duration(minutes: 2)),
        () async {
          final locked = await _LiveDaemon.start(
            binary: daemonBin!,
            allowActions: false,
          );
          addTearDown(locked.close);

          final client = await _connectLive(locked.wsUrl, locked.token);
          addTearDown(client.dispose);

          final core = await client.probeCoreStatus();
          expect(core.isHealthy, isTrue);

          try {
            await client.settingsSet(
              'general',
              <String, dynamic>{'theme': 'dark'},
            );
            fail('settings.set must be rejected when allowActions is false');
          } on DaemonClientException catch (e) {
            expect(e.code, 'rpc_actions_disabled');
          }
        },
      );
    },
  );
}
