// SPDX-License-Identifier: MIT

// Reusable, 100%-verb-complete, stateful in-memory Mock Daemon implementing
// [DaemonTransport] for Flutter E2E and contract tests.
//
// Ground truth:
// - Built-in WS RPC verbs in dispatch.rs and registered handlers in gateway.rs
// - Gated verbs + a conditional H4 gate (`settings.get` for mcp/discord/twitter)
// - 5 WS handshake & control frame families (`auth`, `module:authenticate`,
//   `ping`/`pong`, `transport:connection:heartbeat`, `error`)
// - 9 wire topics, including two historical subscriptions without producers

import 'dart:async';
import 'dart:convert';

import 'package:anima_control/connection/connection_settings.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/providers/provider_policy.dart';

/// Recorded RPC invocation captured by [MockDaemonServer].
class RecordedRpcCall {
  const RecordedRpcCall({
    required this.action,
    required this.payload,
    this.id,
    required this.timestampMs,
  });

  final String action;
  final Map<String, dynamic> payload;
  final Object? id;
  final int timestampMs;
}

/// Typed handler override returning a raw JSON `data` object (or throwing
/// [MockRpcFailure] to emit a typed `rpc` error reply).
typedef MockRpcHandler =
    Object? Function(String action, Map<String, dynamic> payload);

/// Exception thrown by handlers or fault-injection hooks to return a typed
/// `rpc` error reply (`ok: false, error: {code, message}`).
class MockRpcFailure implements Exception {
  const MockRpcFailure(this.code, this.message);

  final String code;
  final String message;

  @override
  String toString() => 'MockRpcFailure($code): $message';
}

/// Helper to create a [DaemonClient] already connected and authenticated
/// against a [MockDaemonServer].
Future<({DaemonClient client, MockDaemonServer server})>
createConnectedMockClient({
  MockDaemonServer? server,
  String token = 'mock-daemon-token',
  bool allowActions = true,
  Duration authTimeout = const Duration(seconds: 2),
  Duration rpcTimeout = const Duration(seconds: 5),
  Duration heartbeatInterval = const Duration(minutes: 10),
  ReconnectPolicy reconnectPolicy = const ReconnectPolicy(maxAttempts: 1),
}) async {
  final mock =
      server ??
      MockDaemonServer(expectedToken: token, allowActions: allowActions);
  final client = DaemonClient(
    transportFactory: () => mock,
    authTimeout: authTimeout,
    rpcTimeout: rpcTimeout,
    heartbeatInterval: heartbeatInterval,
    reconnectPolicy: reconnectPolicy,
  );
  await client.connect(
    ConnectionSettings(
      host: '127.0.0.1',
      port: 6121,
      scheme: 'ws',
      path: '/ws',
      authToken: token,
    ),
  );
  // Drain the microtask queue so the 5 post-auth `event.subscribe` calls settle.
  await Future<void>.delayed(Duration.zero);
  return (client: client, server: mock);
}

/// Stateful, 100%-verb-complete in-memory Mock Daemon implementing
/// [DaemonTransport].
class MockDaemonServer implements DaemonTransport {
  MockDaemonServer({
    this.expectedToken = 'mock-daemon-token',
    this.allowActions = true,
    this.failAuth = false,
    this.hostname = '127.0.0.1',
    this.port = 6121,
    this.version = '0.1.0',
  }) {
    _seedDefaults();
  }

  /// Built-in and registered daemon WS RPC verbs.
  static const Set<String> supportedActions = <String>{
    // Built-in (6)
    'runtime.ping',
    'runtime.status',
    'gateway.config',
    'gateway.auth',
    'event.subscribe',
    'event.unsubscribe',
    // Core (1)
    'core.status',
    // Providers & LLM (16)
    'providers.list',
    'providers.save',
    'providers.delete',
    'providers.get_instance',
    'providers.validate',
    'providers.voices',
    'providers.capabilities',
    'providers.load_model',
    'providers.dispose_instance',
    'providers.voice_designs.list',
    'providers.voice_designs.save',
    'providers.voice_designs.delete',
    'providers.catalog',
    'providers.registry',
    'providers.models',
    'llm.complete',
    // Settings / ControlStrip / i18n (4)
    'settings.get',
    'settings.set',
    'i18n.translate',
    'control_strip.dispatch',
    // Display models / Stickers / Cards (17)
    'display-model.resolve',
    'display-model.list',
    'stickers.list',
    'stickers.put',
    'stickers.get',
    'stickers.delete',
    'cards.list',
    'cards.get',
    'cards.export',
    'cards.import',
    'cards.create',
    'onboarding.commit_starter',
    'cards.update',
    'cards.delete',
    'cards.metadata',
    'cards.metadata.set',
    'cards.outfits.set',
    // Chat (3)
    'chat.send',
    'chat.cancel',
    'chat.history',
    // Memory / Sessions (27)
    'stmm.list',
    'stmm.upsert',
    'stmm.rebuild',
    'stmm.delete',
    'stmm.rebuild_today',
    'stmm.ensure_yesterday',
    'journal.append',
    'journal.search',
    'journal.delete',
    'event_log.append',
    'event_log.recent',
    'event_log.clear',
    'echo.upsert',
    'echo.list',
    'echo.delete',
    'retrieval.status',
    'retrieval.search',
    'sessions.list',
    'sessions.export',
    'sessions.import',
    'sessions.delete',
    'sessions.fork',
    'sessions.activate',
    'sessions.universe.set',
    'sessions.character.set',
    'sessions.auto_title',
    'sessions.create',
    // Speech / whole-clip transcription (2)
    'speech.synthesize',
    'stt.transcribe',
    // MCP / Discord / ACP (23)
    'mcp.list_servers',
    'mcp.tools_list',
    'mcp.tools_call',
    'mcp.config.get',
    'mcp.config.set',
    'mcp.status',
    'mcp.test',
    'discord.status',
    'discord.start',
    'discord.stop',
    'acp.run',
    'acp.prompt',
    'acp.list_agents',
    'acp.list_sessions',
    'acp.cancel',
    'acp.answer_permission',
    'acp.create_session',
    'acp.load_session',
    'acp.resume_session',
    'acp.close_session',
    'acp.delete_session',
    'acp.set_mode',
    'acp.set_config_option',
    // Gaming / Vault / DatingSim / Vision (12)
    'gaming.ping',
    'vault.status',
    'vault.secret_key_policy',
    'vault.archive.collect',
    'vault.archive.inspect',
    'vault.archive.apply',
    'sessions.media.scrub',
    'dating_sim.get',
    'dating_sim.set',
    'dating_sim.evaluate',
    'dating_sim.generate_narrative',
    'vision.describe',
  };

  /// Unconditionally action-gated RPC verbs (require `allowActions=true`).
  static const Set<String> gatedActions = <String>{
    'providers.save',
    'providers.delete',
    'providers.validate',
    'providers.load_model',
    'providers.dispose_instance',
    'providers.voice_designs.save',
    'providers.voice_designs.delete',
    'providers.models',
    'llm.complete',
    'settings.set',
    'gaming.ping',
    'control_strip.dispatch',
    'stickers.put',
    'stickers.delete',
    'vault.archive.collect',
    'vault.archive.apply',
    'sessions.media.scrub',
    'chat.send',
    'chat.cancel',
    'stmm.upsert',
    'stmm.rebuild',
    'stmm.delete',
    'stmm.rebuild_today',
    'stmm.ensure_yesterday',
    'journal.append',
    'journal.delete',
    'event_log.append',
    'event_log.clear',
    'dating_sim.set',
    'dating_sim.generate_narrative',
    'echo.upsert',
    'echo.delete',
    'cards.import',
    'cards.create',
    'onboarding.commit_starter',
    'cards.update',
    'cards.delete',
    'cards.metadata.set',
    'cards.outfits.set',
    'sessions.import',
    'sessions.delete',
    'sessions.fork',
    'sessions.activate',
    'sessions.universe.set',
    'sessions.character.set',
    'sessions.auto_title',
    'sessions.create',
    'mcp.list_servers',
    'mcp.tools_list',
    'mcp.tools_call',
    'mcp.config.get',
    'mcp.config.set',
    'mcp.test',
    'discord.start',
    'discord.stop',
    'acp.run',
    'acp.prompt',
    'acp.list_sessions',
    'acp.cancel',
    'acp.answer_permission',
    'acp.create_session',
    'acp.load_session',
    'acp.resume_session',
    'acp.close_session',
    'acp.delete_session',
    'acp.set_mode',
    'acp.set_config_option',
    'speech.synthesize',
    'stt.transcribe',
    'vision.describe',
  };

  /// H4 secret-bearing settings sections that require `allowActions=true` on
  /// `settings.get` (matches `settings_section_requires_actions` in core.rs).
  static const Set<String> secretSettingsSections = <String>{
    'mcp',
    'discord',
    'twitter',
  };

  /// All 9 EventTopic wire names.
  static const Set<String> supportedEventTopics = <String>{
    'lip_sync.rms',
    'emotion.tag',
    'token.delta',
    'presence.changed',
    'status.changed',
    'settings.changed',
    // Still valid subscription names, not active session producers.
    'live_session.frame',
    'stt_session.frame',
    'acp.event',
  };

  String expectedToken;
  bool failAuth;
  final String hostname;
  final int port;
  final String version;

  bool allowActions;
  void setAllowActions(bool value) => allowActions = value;

  // --- Transport plumbing ---------------------------------------------------

  final StreamController<String> _messages =
      StreamController<String>.broadcast();
  final StreamController<Object> _errors = StreamController<Object>.broadcast();

  bool _connected = false;
  bool _authenticated = false;
  int _sessionStartedMs = 0;
  final int _startedAtMs = DateTime.now().millisecondsSinceEpoch;
  int _eventSeq = 0;
  int _idSeq = 0;

  final Set<String> _subscribedTopics = <String>{};
  Set<String> get subscribedTopics => Set<String>.unmodifiable(_subscribedTopics);

  final List<String> sentFrames = <String>[];
  final List<RecordedRpcCall> recordedCalls = <RecordedRpcCall>[];

  // Fault injection hooks
  final Map<String, MockRpcFailure> _nextFailures = <String, MockRpcFailure>{};
  final Map<String, MockRpcHandler> _overrides = <String, MockRpcHandler>{};

  /// Queue a one-shot RPC error for the next call to [action].
  void failNext(String action, String code, String message) {
    _nextFailures[action] = MockRpcFailure(code, message);
  }

  /// Override the handler for [action] (pass `null` to restore default).
  void overrideHandler(String action, MockRpcHandler? handler) {
    if (handler == null) {
      _overrides.remove(action);
    } else {
      _overrides[action] = handler;
    }
  }

  /// Simulate an unexpected transport disconnect.
  void simulateDisconnect([Object error = const TransportClosed()]) {
    _connected = false;
    _authenticated = false;
    _subscribedTopics.clear();
    if (!_errors.isClosed) _errors.add(error);
  }

  /// Emit a server→client `event` frame on [topic] if the client is
  /// authenticated and subscribed to [topic] (or if [force] is true).
  bool emitEvent(
    String topic,
    Map<String, dynamic> payload, {
    Object? id,
    bool force = false,
  }) {
    if (!_connected || !_authenticated) return false;
    if (!force && !_subscribedTopics.contains(topic)) return false;
    final data = Map<String, dynamic>.from(payload);
    data.putIfAbsent('seq', () => ++_eventSeq);
    data.putIfAbsent('ts_ms', () => _nowMs());
    final frame = <String, dynamic>{
      'type': 'event',
      'topic': topic,
      'data': data,
      if (id != null) 'id': id,
    };
    _pushServerFrame(frame);
    return true;
  }

  // --- Stateful stores ------------------------------------------------------

  final Map<String, Map<String, dynamic>> _settings =
      <String, Map<String, dynamic>>{};
  final Map<String, Map<String, dynamic>> _providers =
      <String, Map<String, dynamic>>{};
  int _lastProviderRevision = 0;
  final Map<String, List<Map<String, dynamic>>> _voiceDesigns =
      <String, List<Map<String, dynamic>>>{};
  final Map<String, Map<String, dynamic>> _cards =
      <String, Map<String, dynamic>>{};
  final Map<String, ({bool liked, bool bookmarked})> _cardMeta =
      <String, ({bool liked, bool bookmarked})>{};
  final Map<String, Map<String, dynamic>> _displayModels =
      <String, Map<String, dynamic>>{};
  final Map<String, Map<String, dynamic>> _stickers =
      <String, Map<String, dynamic>>{};
  final Map<String, Map<String, dynamic>> _sessions =
      <String, Map<String, dynamic>>{};
  final Map<String, List<Map<String, dynamic>>> _messagesBySession =
      <String, List<Map<String, dynamic>>>{};
  String? _activeSessionId;
  final Set<String> _inFlightChatSessions = <String>{};

  final Map<String, Map<String, dynamic>> _stmmSummaries =
      <String, Map<String, dynamic>>{};
  final List<Map<String, dynamic>> _journalEntries = <Map<String, dynamic>>[];
  final Map<String, Map<String, dynamic>> _echoChips =
      <String, Map<String, dynamic>>{};
  final List<Map<String, dynamic>> _eventLog = <Map<String, dynamic>>[];
  final Map<String, String> _datingSimStates = <String, String>{};

  bool _discordRunning = false;
  final Map<String, Map<String, dynamic>> _acpSessions =
      <String, Map<String, dynamic>>{};
  final Map<String, Map<String, dynamic>> _acpPendingPermissions =
      <String, Map<String, dynamic>>{};
  bool _statusEmittedOnce = false;

  /// Optional scripted assistant reply for `chat.send` (may include ACT tags).
  String nextChatReply = '<|ACT:emotion:happy:0.9|>Hello from mock daemon!';

  /// Whether `acp.run` / `acp.prompt` emits a permission event before finishing
  /// when `permission_policy` is `'prompt'`.
  bool emitAcpPermissionOnPromptPolicy = true;

  void _seedDefaults() {
    _settings.addAll(<String, Map<String, dynamic>>{
      'chat': <String, dynamic>{'streaming': true},
      'captions': <String, dynamic>{'enabled': true, 'position': 'bottom'},
      'theme': <String, dynamic>{'mode': 'dark', 'seedColor': '#6750A4'},
      'general': <String, dynamic>{'language': 'en'},
      'control-strip': <String, dynamic>{'captionOpen': false, 'dock': 'right'},
      'stage-window': <String, dynamic>{'visible': true},
      'user-profile': <String, dynamic>{'name': 'User'},
      'discord': <String, dynamic>{'enabled': false, 'token': ''},
      'mcp': <String, dynamic>{'servers': <String, dynamic>{}},
      'twitter': <String, dynamic>{'enabled': false, 'apiKey': ''},
      'onboarding': <String, dynamic>{'completed': false},
      'chat-provider': <String, dynamic>{
        'activeProvider': 'openai',
        'activeModel': 'gpt-4o',
      },
      'consciousness': <String, dynamic>{
        'activeProvider': 'openai',
        'activeModel': 'gpt-4o',
      },
      'stage-model': <String, dynamic>{'selectedModelId': 'vrm-default'},
      'awareness': <String, dynamic>{'enabled': false},
      'memory': <String, dynamic>{'stmmEnabled': true},
      'voices': <String, dynamic>{'designs': <String, dynamic>{}},
    });

    _providers['openai'] = <String, dynamic>{
      'id': 'openai',
      'kind': 'open-ai-compatible',
      'model': 'gpt-4o',
      'baseUrl': 'https://api.openai.com/v1',
      'enabled': true,
      'updatedAt': _nextProviderRevision(),
      'instanceId': '',
      'label': 'OpenAI',
      'isPrimary': true,
      'config': <String, dynamic>{
        'base_url': 'https://api.openai.com/v1',
        'model': 'gpt-4o',
        'apiKey': 'sk-mock-secret-never-echoed',
      },
    };

    _displayModels['vrm-default'] = <String, dynamic>{
      'id': 'vrm-default',
      'name': 'Default VRM',
      'format': 'vrm',
      'source': 'builtin',
      'file': 'default.vrm',
      'url': 'https://example.invalid/default.vrm',
    };
  }

  // --- DaemonTransport implementation ---------------------------------------

  @override
  Stream<String> get messages => _messages.stream;

  @override
  Stream<Object> get errors => _errors.stream;

  @override
  bool get isConnected => _connected;

  @override
  Future<void> connect(Uri endpoint) async {
    _connected = true;
    _authenticated = false;
    _subscribedTopics.clear();
  }

  @override
  void send(String frame) {
    sentFrames.add(frame);
    if (!_connected) return;
    // Deliver replies asynchronously like a real socket.
    scheduleMicrotask(() => _handleClientFrame(frame));
  }

  @override
  Future<void> close() async {
    _connected = false;
    _authenticated = false;
    _subscribedTopics.clear();
  }

  @override
  void dispose() {
    _connected = false;
    _authenticated = false;
    _subscribedTopics.clear();
    if (!_messages.isClosed) _messages.close();
    if (!_errors.isClosed) _errors.close();
  }

  void _pushServerFrame(Map<String, dynamic> frame) {
    if (!_connected || _messages.isClosed) return;
    _messages.add(jsonEncode(frame));
  }

  int _nowMs() => DateTime.now().millisecondsSinceEpoch;
  String _nextId(String prefix) => '$prefix-${++_idSeq}';

  // --- Frame dispatcher -----------------------------------------------------

  void _handleClientFrame(String raw) {
    if (!_connected) return;
    Object? decoded;
    try {
      decoded = jsonDecode(raw);
    } on FormatException {
      _pushErrorFrame('bad_message', 'invalid JSON frame');
      return;
    }
    if (decoded is! Map<String, dynamic>) {
      _pushErrorFrame('bad_message', 'frame must be a JSON object');
      return;
    }

    final type = decoded['type'];
    if (!_authenticated) {
      _handlePreAuthFrame(type, decoded);
      return;
    }

    switch (type) {
      case 'ping':
        _pushServerFrame(<String, dynamic>{'type': 'pong'});
        return;
      case 'transport:connection:heartbeat':
        _pushServerFrame(<String, dynamic>{
          'type': 'transport:connection:heartbeat',
          'data': <String, dynamic>{
            'kind': 'pong',
            'message': '💛',
            'at': _nowMs(),
          },
        });
        return;
      case 'auth':
        _pushServerFrame(<String, dynamic>{'type': 'auth', 'ok': true});
        return;
      case 'module:authenticate':
        _pushServerFrame(<String, dynamic>{
          'type': 'module:authenticated',
          'data': <String, dynamic>{'authenticated': true},
        });
        return;
      case 'rpc':
        _handleRpcFrame(decoded);
        return;
      default:
        _pushErrorFrame('bad_message', 'unknown frame type: $type');
        return;
    }
  }

  void _handlePreAuthFrame(Object? type, Map<String, dynamic> decoded) {
    if (type == 'auth') {
      final token = decoded['authToken'];
      if (failAuth || token is! String || token != expectedToken) {
        _pushErrorFrame('invalid_token', 'invalid token');
        return;
      }
      _authenticated = true;
      _sessionStartedMs = _nowMs();
      _pushServerFrame(<String, dynamic>{'type': 'auth', 'ok': true});
      return;
    }
    if (type == 'module:authenticate') {
      final data = decoded['data'];
      final token = data is Map<String, dynamic> ? data['token'] : null;
      if (failAuth || token is! String || token != expectedToken) {
        _pushErrorFrame('invalid_token', 'invalid token');
        return;
      }
      _authenticated = true;
      _sessionStartedMs = _nowMs();
      _pushServerFrame(<String, dynamic>{
        'type': 'module:authenticated',
        'data': <String, dynamic>{'authenticated': true},
      });
      return;
    }
    _pushErrorFrame('auth_required', 'first frame must authenticate');
  }

  void _pushErrorFrame(String code, String message) {
    _pushServerFrame(<String, dynamic>{
      'type': 'error',
      'error': <String, dynamic>{'code': code, 'message': message},
    });
  }

  void _pushRpcOk(String action, Object? data, Object? id) {
    _pushServerFrame(<String, dynamic>{
      'type': 'rpc',
      'action': action,
      'ok': true,
      'data': data,
      if (id != null) 'id': id,
    });
  }

  void _pushRpcError(String action, String code, String message, Object? id) {
    _pushServerFrame(<String, dynamic>{
      'type': 'rpc',
      'action': action,
      'ok': false,
      'error': <String, dynamic>{'code': code, 'message': message},
      if (id != null) 'id': id,
    });
  }

  void _handleRpcFrame(Map<String, dynamic> frame) {
    final action = frame['action'];
    final id = frame['id'];
    if (action is! String || action.isEmpty) {
      _pushRpcError('', 'rpc_bad_payload', 'missing action', id);
      return;
    }

    // Payload validation matches dispatch.rs: missing -> {}, non-object -> rpc_bad_payload.
    final rawPayload = frame['payload'];
    final Map<String, dynamic> payload;
    if (!frame.containsKey('payload')) {
      payload = const <String, dynamic>{};
    } else if (rawPayload is Map<String, dynamic>) {
      payload = rawPayload;
    } else {
      _pushRpcError(
        action,
        'rpc_bad_payload',
        'rpc payload must be a JSON object',
        id,
      );
      return;
    }

    recordedCalls.add(
      RecordedRpcCall(
        action: action,
        payload: Map<String, dynamic>.from(payload),
        id: id,
        timestampMs: _nowMs(),
      ),
    );

    // Fault injection: one-shot failure
    final nextFail = _nextFailures.remove(action);
    if (nextFail != null) {
      _pushRpcError(action, nextFail.code, nextFail.message, id);
      return;
    }

    // Override hook (runs before default table, after payload validation)
    final override = _overrides[action];
    if (override != null) {
      try {
        final result = override(action, payload);
        _pushRpcOk(action, result, id);
      } on MockRpcFailure catch (e) {
        _pushRpcError(action, e.code, e.message, id);
      } on Object catch (e) {
        _pushRpcError(action, 'rpc_handler_error', '$e', id);
      }
      return;
    }

    // Unknown action check
    if (!supportedActions.contains(action)) {
      if (action.startsWith('renderer.')) {
        _pushRpcError(
          action,
          'rpc_not_implemented',
          '$action is not wired in this build',
          id,
        );
      } else {
        _pushRpcError(
          action,
          'rpc_unknown_method',
          "unknown rpc method: '$action'",
          id,
        );
      }
      return;
    }

    // Action gate check
    if (gatedActions.contains(action) && !allowActions) {
      _pushRpcError(
        action,
        'rpc_actions_disabled',
        'gateway actions are disabled (set allowActions=true to enable)',
        id,
      );
      return;
    }

    try {
      final result = _dispatchAction(action, payload);
      _pushRpcOk(action, result, id);
    } on MockRpcFailure catch (e) {
      _pushRpcError(action, e.code, e.message, id);
    } on Object catch (e) {
      _pushRpcError(action, 'rpc_handler_error', '$e', id);
    }
  }

  // --- Action dispatch ------------------------------------------------------

  Object? _dispatchAction(String action, Map<String, dynamic> p) {
    switch (action) {
      // --- Built-ins (6) ----------------------------------------------------
      case 'runtime.ping':
        final now = _nowMs();
        return <String, dynamic>{
          'pong': true,
          'time': now ~/ 1000,
          'uptimeSeconds': (now - _startedAtMs) ~/ 1000,
        };
      case 'runtime.status':
        return <String, dynamic>{
          'app': 'anima-daemon',
          'version': version,
          'pid': 1234,
          'uptimeSeconds': (_nowMs() - _startedAtMs) ~/ 1000,
          'protocol': kProtocolId,
        };
      case 'gateway.config':
        return <String, dynamic>{'hostname': hostname, 'port': port};
      case 'gateway.auth':
        return <String, dynamic>{
          'authenticated': true,
          'sessionStartedMs': _sessionStartedMs,
        };
      case 'event.subscribe':
        return _handleEventSubscribe(p, subscribe: true);
      case 'event.unsubscribe':
        return _handleEventSubscribe(p, subscribe: false);

      // --- Core (1) ---------------------------------------------------------
      case 'core.status':
        final totalMessages = _messagesBySession.values.fold<int>(
          0,
          (sum, list) => sum + list.length,
        );
        if (!_statusEmittedOnce) {
          _statusEmittedOnce = true;
          scheduleMicrotask(() {
            emitEvent('status.changed', <String, dynamic>{
              'core_available': true,
              'store_available': true,
              'store_health': 'ok',
            });
          });
        }
        return <String, dynamic>{
          'app': 'anima-daemon',
          'version': version,
          'coreAvailable': true,
          'storeAvailable': true,
          'storeHealth': 'ok',
          'protocol': kProtocolId,
          'sessionCount': _sessions.length,
          'messageCount': totalMessages,
        };

      // --- Settings / ControlStrip / i18n (4) -------------------------------
      case 'settings.get':
        return _handleSettingsGet(p);
      case 'settings.set':
        return _handleSettingsSet(p);
      case 'i18n.translate':
        throw const MockRpcFailure(
          'rpc_handler_error',
          'i18n.translate: not implemented (anima-i18n retired; '
              'locale resolution is not available in the daemon)',
        );
      case 'control_strip.dispatch':
        return _handleControlStripDispatch(p);

      // --- Providers & LLM (16) ---------------------------------------------
      case 'providers.list':
        return <String, dynamic>{
          'providers': _providers.values
              .map(_redactProviderForList)
              .toList(growable: false),
        };
      case 'providers.save':
        return _handleProvidersSave(p);
      case 'providers.delete':
        return _handleProvidersDelete(p);
      case 'providers.get_instance':
        return _handleProvidersGetInstance(p);
      case 'providers.validate':
        return _handleProvidersValidate(p);
      case 'providers.voices':
        return _handleProvidersVoices(p);
      case 'providers.capabilities':
        return _handleProvidersCapabilities(p);
      case 'providers.load_model':
        final pid = (p['providerId'] ?? '').toString();
        final isLocal = pid == 'kokoro-local';
        return <String, dynamic>{
          'providerId': pid,
          'loaded': isLocal,
          'note': isLocal
              ? 'kokoro-local ready (mock)'
              : 'runs remotely or on device',
        };
      case 'providers.dispose_instance':
        final pid = (p['providerId'] ?? '').toString();
        return <String, dynamic>{
          'providerId': pid,
          'disposed': true,
          'note': 'disposed (mock)',
        };
      case 'providers.voice_designs.list':
        final pid = (p['providerId'] ?? '').toString();
        return <String, dynamic>{
          'designs': List<Map<String, dynamic>>.from(
            _voiceDesigns[pid] ?? const <Map<String, dynamic>>[],
          ),
        };
      case 'providers.voice_designs.save':
        return _handleVoiceDesignsSave(p);
      case 'providers.voice_designs.delete':
        return _handleVoiceDesignsDelete(p);
      case 'providers.catalog':
        return <String, dynamic>{
          'version': '1',
          'generatedAt': '2026-01-01T00:00:00Z',
          'tier': 'free',
          'counts': <String, dynamic>{'platforms': 1, 'models': 1},
          'platforms': <Object?>[
            <String, dynamic>{'id': 'openai', 'name': 'OpenAI'},
          ],
          'models': <Object?>[
            <String, dynamic>{'id': 'gpt-4o', 'provider': 'openai'},
          ],
          'quirks': <Object?>[],
          'embeddings': <Object?>[],
          'transcriptionModels': <Object?>[],
          'videoModels': <Object?>[],
          'searchEngines': <Object?>[],
          'decisionModels': <Object?>[],
        };
      case 'providers.registry':
        return <String, dynamic>{
          'version': 1,
          'providers': <Map<String, dynamic>>[
            <String, dynamic>{
              'id': 'openai',
              'label': 'OpenAI',
              'category': 'chat',
              'kind': 'open-ai-compatible',
              'baseUrl': 'https://api.openai.com/v1',
              'defaultModel': 'gpt-4o',
              'requiresApiKey': true,
              'credentials': <Map<String, dynamic>>[
                <String, dynamic>{
                  'key': 'apiKey',
                  'label': 'API Key',
                  'secret': true,
                  'required': true,
                },
              ],
            },
            <String, dynamic>{
              'id': 'kokoro-local',
              'label': 'Kokoro Local',
              'category': 'speech',
              'kind': 'kokoro',
              'requiresApiKey': false,
            },
            <String, dynamic>{
              'id': 'whisper-local',
              'label': 'Whisper (Local)',
              'category': 'transcription',
              'baseUrl': null,
              'compat': <String, dynamic>{'chat': false, 'streaming': false},
            },
          ],
        };
      case 'providers.models':
        final String pid;
        if (p['definitionId'] is String) {
          pid = _reqStr(p, 'definitionId');
        } else {
          final row = _providerRow(_reqStr(p, 'providerId'));
          if (row == null || row['enabled'] != true) {
            throw const MockRpcFailure('rpc_handler_error', 'provider not found');
          }
          pid = row['id'] as String;
        }
        return <String, dynamic>{
          'providerId': pid,
          'models': <Map<String, dynamic>>[
            <String, dynamic>{'id': 'gpt-4o', 'ownedBy': pid},
            <String, dynamic>{'id': 'gpt-4o-mini', 'ownedBy': pid},
          ],
        };
      case 'llm.complete':
        return _handleLlmComplete(p);

      // --- Display models / Stickers / Cards (17) ---------------------------
      case 'display-model.resolve':
        final id = _reqStr(p, 'id');
        final model = _displayModels[id];
        if (model == null) {
          throw MockRpcFailure('rpc_handler_error', 'display model not found: $id');
        }
        return Map<String, dynamic>.from(model);
      case 'display-model.list':
        return <String, dynamic>{
          'models': _displayModels.values
              .map((m) => Map<String, dynamic>.from(m))
              .toList(growable: false),
        };
      case 'stickers.list':
        return <String, dynamic>{
          'stickers': _stickers.values
              .map(_stickerInfoOnly)
              .toList(growable: false),
        };
      case 'stickers.put':
        return _handleStickersPut(p);
      case 'stickers.get':
        final id = _reqStr(p, 'id');
        final s = _stickers[id];
        if (s == null) {
          throw MockRpcFailure('rpc_handler_error', 'sticker not found: $id');
        }
        return <String, dynamic>{
          'id': s['id'],
          'name': s['name'],
          'dataB64': s['dataB64'],
        };
      case 'stickers.delete':
        final id = _reqStr(p, 'id');
        return <String, dynamic>{'deleted': _stickers.remove(id) != null};
      case 'cards.list':
        return _handleCardsList(p);
      case 'cards.get':
        final id = _reqStr(p, 'id');
        final entry = _cards[id];
        return <String, dynamic>{
          'card': entry == null ? null : _deepCopy(entry['document']),
        };
      case 'cards.export':
        final id = _reqStr(p, 'id');
        final entry = _cards[id];
        if (entry == null) {
          throw MockRpcFailure('rpc_handler_error', 'card not found: $id');
        }
        final doc = _deepCopy(entry['document']);
        return <String, dynamic>{
          'card': doc,
          'json': jsonEncode(doc),
          'pngBase64': null,
        };
      case 'cards.import':
        return _handleCardsImport(p);
      case 'cards.create':
        return _handleCardsCreate(p, commitOnboarding: false);
      case 'onboarding.commit_starter':
        return _handleCardsCreate(p, commitOnboarding: true);
      case 'cards.update':
        return _handleCardsUpdate(p);
      case 'cards.delete':
        final id = _reqStr(p, 'id');
        final deleted = _cards.remove(id) != null;
        _cardMeta.remove(id);
        return <String, dynamic>{'deleted': deleted};
      case 'cards.metadata':
        final id = _reqStr(p, 'id');
        final meta = _cardMeta[id] ?? (liked: false, bookmarked: false);
        return <String, dynamic>{
          'id': id,
          'liked': meta.liked,
          'bookmarked': meta.bookmarked,
        };
      case 'cards.metadata.set':
        final id = _reqStr(p, 'id');
        final liked = p['liked'] == true;
        final bookmarked = p['bookmarked'] == true;
        _cardMeta[id] = (liked: liked, bookmarked: bookmarked);
        return <String, dynamic>{
          'id': id,
          'liked': liked,
          'bookmarked': bookmarked,
        };
      case 'cards.outfits.set':
        return _handleCardsOutfitsSet(p);

      // --- Chat (3) ---------------------------------------------------------
      case 'chat.send':
        return _handleChatSend(p);
      case 'chat.cancel':
        return _handleChatCancel(p);
      case 'chat.history':
        return _handleChatHistory(p);

      // --- Memory / Sessions (27) -------------------------------------------
      case 'stmm.list':
        final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 50;
        final rows = _stmmSummaries.values.take(limit).toList(growable: false);
        return <String, dynamic>{'summaries': rows};
      case 'stmm.upsert':
        return _handleStmmUpsert(p);
      case 'stmm.rebuild':
        return <String, dynamic>{
          'created': 1,
          'updated': 0,
          'skipped': 0,
          'pruned': 0,
        };
      case 'stmm.delete':
        final id = _reqStr(p, 'id');
        return <String, dynamic>{'deleted': _stmmSummaries.remove(id) != null};
      case 'stmm.rebuild_today':
        return <String, dynamic>{
          'created': 0,
          'updated': 1,
          'skipped': 0,
          'pruned': 0,
        };
      case 'stmm.ensure_yesterday':
        return <String, dynamic>{'created': true};
      case 'journal.append':
        return _handleJournalAppend(p);
      case 'journal.search':
        return _handleJournalSearch(p);
      case 'journal.delete':
        final id = _reqStr(p, 'id');
        final before = _journalEntries.length;
        _journalEntries.removeWhere((e) => e['id'] == id);
        return <String, dynamic>{'deleted': _journalEntries.length < before};
      case 'event_log.append':
        return _handleEventLogAppend(p);
      case 'event_log.recent':
        final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 6;
        final recent = _eventLog.reversed
            .take(limit)
            .toList(growable: false);
        final text = recent
            .map((e) => (e['textSummary'] ?? '').toString())
            .join('\n');
        return <String, dynamic>{'events': recent, 'text': text};
      case 'event_log.clear':
        _eventLog.clear();
        return <String, dynamic>{'ok': true};
      case 'echo.upsert':
        return _handleEchoUpsert(p);
      case 'echo.list':
        final charId = (p['character_id'] ?? '').toString().trim();
        final univId =
            (p['universe_id'] ?? p['universeId'] ?? '').toString().trim();
        final chips = _echoChips.values
            .where((c) {
              if (charId.isNotEmpty && c['character_id'] != charId) {
                return false;
              }
              if (univId.isNotEmpty && c['universe_id'] != univId) {
                return false;
              }
              return true;
            })
            .toList(growable: false);
        return <String, dynamic>{'chips': chips};
      case 'echo.delete':
        final id = _reqStr(p, 'id');
        return <String, dynamic>{'ok': _echoChips.remove(id) != null};
      case 'retrieval.status':
        return <String, dynamic>{'available': true};
      case 'retrieval.search':
        return <String, dynamic>{
          'available': false,
          'entries': const <Object?>[],
          'results': const <Object?>[],
        };
      case 'sessions.list':
        return _handleSessionsList(p);
      case 'sessions.export':
        return _handleSessionsExport(p);
      case 'sessions.import':
        return _handleSessionsImport(p);
      case 'sessions.delete':
        final sid = (p['sessionId'] ?? p['session_id'] ?? '').toString();
        final deleted = _sessions.remove(sid) != null;
        _messagesBySession.remove(sid);
        if (_activeSessionId == sid) _activeSessionId = null;
        return <String, dynamic>{'deleted': deleted};
      case 'sessions.fork':
        return _handleSessionsFork(p);
      case 'sessions.activate':
        return _handleSessionsActivate(p);
      case 'sessions.universe.set':
        return _handleSessionsMetaSet(p, key: 'universe_id', metaKey: 'universeId');
      case 'sessions.character.set':
        return _handleSessionsMetaSet(p, key: 'character_id', metaKey: 'characterId');
      case 'sessions.auto_title':
        return _handleSessionsAutoTitle(p);
      case 'sessions.create':
        return _handleSessionsCreate(p);

      // --- Speech / whole-clip transcription (2) -----------------------------
      case 'speech.synthesize':
        final bytes = utf8.encode('MOCK-PCM-AUDIO');
        return <String, dynamic>{
          'audio': base64Encode(bytes),
          'bytes': bytes.length,
        };
      case 'stt.transcribe':
        _rejectClientCredentials('stt.transcribe', p);
        final provider = p['provider_id'] ?? p['providerId'];
        if (p.keys.any((key) => key.startsWith('expected'))) {
          if (p.containsKey('provider_id') || p.containsKey('instanceId') ||
              p.containsKey('instance_id') || p.keys.any((key) =>
                  key.startsWith('expected') && key != 'expectedProviderId' && key != 'expectedUpdatedAt')) {
            throw _invalidReview;
          }
          final row = _dictationRow(provider);
          final instance = row['instanceId'] as String;
          final exact = '${row['id']}:${instance.isEmpty ? '*' : instance}';
          if (p['expectedProviderId'] != exact || !_matchesReview(p, row)) {
            throw _invalidReview;
          }
        } else if (provider != null && provider != 'whisper-local' &&
            (provider is! String || !supportsTranscription(provider) ||
                _providerRow(provider)?['enabled'] != true)) {
          throw const MockRpcFailure('rpc_handler_error', 'transcription provider unavailable');
        }
        return <String, dynamic>{'text': 'mock transcript'};

      // --- MCP / Discord / ACP (23) -----------------------------------------
      case 'mcp.list_servers':
        return <String, dynamic>{
          'servers': <Map<String, dynamic>>[
            <String, dynamic>{
              'name': 'filesystem',
              'description': 'Mock MCP filesystem server',
              'url': 'https://mcp.example.invalid/filesystem',
              'version': '1.0.0',
            },
          ],
        };
      case 'mcp.tools_list':
        return <String, dynamic>{
          'tools': <Map<String, dynamic>>[
            <String, dynamic>{
              'name': 'echo',
              'description': 'Echoes input text',
              'inputSchema': <String, dynamic>{'type': 'object'},
            },
          ],
        };
      case 'mcp.tools_call':
        final tool = _reqStr(p, 'tool');
        final args = p['arguments'] is Map<String, dynamic>
            ? p['arguments'] as Map<String, dynamic>
            : const <String, dynamic>{};
        final text = 'mock:$tool(${jsonEncode(args)})';
        return <String, dynamic>{
          'text': text,
          'content': <Map<String, dynamic>>[
            <String, dynamic>{'type': 'text', 'text': text},
          ],
          'structuredContent': args,
          'isError': false,
        };
      case 'mcp.config.get':
        return _maskedMcpConfig();
      case 'mcp.config.set':
        _settings['mcp'] = _mergeMaps(
          _settings['mcp'] ?? <String, dynamic>{},
          p,
        );
        scheduleMicrotask(() {
          emitEvent('settings.changed', <String, dynamic>{'section': 'mcp'});
        });
        return <String, dynamic>{'ok': true};
      case 'mcp.status':
        final raw = _settings['mcp'] ?? const <String, dynamic>{};
        final names = raw.entries
            .where(
              (e) => e.value is Map && (e.value as Map)['enabled'] != false,
            )
            .map((e) => e.key.toString())
            .toList()
          ..sort();
        return <String, dynamic>{'servers': names};
      case 'mcp.test':
        return <String, dynamic>{'ok': true, 'toolCount': 1};
      case 'discord.status':
        final token = (_settings['discord']?['token'] ?? '').toString();
        // Exact Rust wire shape (`DiscordStatusReply` with camelCase rename_all,
        // matching crates/anima-channel/fixtures/golden/discord_status.reply.json).
        return <String, dynamic>{
          'running': _discordRunning,
          'hasToken': token.isNotEmpty,
        };
      case 'discord.start':
        _discordRunning = true;
        _settings['discord'] = <String, dynamic>{
          ...?_settings['discord'],
          'enabled': true,
        };
        scheduleMicrotask(() {
          emitEvent('settings.changed', <String, dynamic>{'section': 'discord'});
        });
        return <String, dynamic>{
          'ok': true,
          'connected': false,
          'stub': true,
        };
      case 'discord.stop':
        _discordRunning = false;
        _settings['discord'] = <String, dynamic>{
          ...?_settings['discord'],
          'enabled': false,
        };
        scheduleMicrotask(() {
          emitEvent('settings.changed', <String, dynamic>{'section': 'discord'});
        });
        return <String, dynamic>{
          'ok': true,
          'connected': false,
          'stub': true,
        };
      case 'acp.list_agents':
        return <String, dynamic>{
          'agents': <Map<String, dynamic>>[
            <String, dynamic>{
              'name': 'mock-agent',
              'command': 'mock-acp-bin',
              'args': const <String>[],
            },
          ],
        };
      case 'acp.list_sessions':
        return <String, dynamic>{
          'sessions': _acpSessions.values
              .map(
                (s) => <String, dynamic>{
                  'sessionId': s['sessionId'],
                  'cwd': s['cwd'] ?? '/tmp',
                  'title': s['title'] ?? 'Mock ACP Session',
                  'updatedAt': s['updatedAt'],
                },
              )
              .toList(growable: false),
        };
      case 'acp.create_session':
        return _handleAcpCreateSession(p);
      case 'acp.run':
        return _handleAcpRunOrPrompt(p, isRun: true);
      case 'acp.prompt':
        return _handleAcpRunOrPrompt(p, isRun: false);
      case 'acp.cancel':
        final sid = _reqStr(p, 'session_id');
        return <String, dynamic>{'ok': true, 'sessionId': sid};
      case 'acp.answer_permission':
        final reqId = _reqStr(p, 'requestId');
        final decision = _reqStr(p, 'decision');
        _acpPendingPermissions.remove(reqId);
        return <String, dynamic>{
          'ok': true,
          'requestId': reqId,
          'decision': decision,
        };
      case 'acp.load_session':
      case 'acp.resume_session':
        return _handleAcpLoadOrResume(p);
      case 'acp.close_session':
        final sid = _reqStr(p, 'session_id');
        _acpSessions.remove(sid);
        return <String, dynamic>{
          'ok': true,
          'sessionId': sid,
          'acknowledged': true,
          'refusal': null,
        };
      case 'acp.delete_session':
        final sid = _reqStr(p, 'session_id');
        _acpSessions.remove(sid);
        return <String, dynamic>{
          'ok': true,
          'sessionId': sid,
          'acknowledged': true,
          'refusal': null,
        };
      case 'acp.set_mode':
        final sid = _reqStr(p, 'session_id');
        final modeId = _reqStr(p, 'mode_id');
        final s = _acpSessions[sid];
        if (s != null) s['modeId'] = modeId;
        return <String, dynamic>{
          'ok': true,
          'sessionId': sid,
          'modeId': modeId,
        };
      case 'acp.set_config_option':
        final sid = _reqStr(p, 'session_id');
        final cfgId = _reqStr(p, 'config_id');
        final val = p['value'];
        final s = _acpSessions[sid];
        if (s != null) {
          final opts = (s['configOptions'] as Map<String, dynamic>?) ??
              <String, dynamic>{};
          opts[cfgId] = val;
          s['configOptions'] = opts;
        }
        return <String, dynamic>{
          'ok': true,
          'sessionId': sid,
          'configId': cfgId,
          'configOptions': <Map<String, dynamic>>[
            <String, dynamic>{'id': cfgId, 'currentValue': val},
          ],
        };

      // --- Gaming / Vault / DatingSim / Vision (12) -------------------------
      case 'gaming.ping':
        _reqStr(p, 'host');
        return <String, dynamic>{'reachable': true, 'latencyMs': 4};
      case 'vault.status':
        final msgCount = _messagesBySession.values.fold<int>(
          0,
          (sum, list) => sum + list.length,
        );
        return <String, dynamic>{
          'available': true,
          'stats': <String, dynamic>{
            'chats': <String, dynamic>{
              'sessions': _sessions.length,
              'messages': msgCount,
              'bytes': msgCount * 64,
            },
            'memory': <String, dynamic>{
              'summaries': _stmmSummaries.length,
              'journalEntries': _journalEntries.length,
              'bytes': (_stmmSummaries.length + _journalEntries.length) * 64,
            },
            'providers': <String, dynamic>{
              'count': _providers.length,
              'bytes': _providers.length * 128,
            },
            'characters': <String, dynamic>{
              'count': _cards.length,
              'bytes': _cards.length * 128,
            },
          },
        };
      case 'vault.secret_key_policy':
        return <String, dynamic>{
          'substrings': const <String>['apikey', 'token', 'secret', 'password'],
          'suffixes': const <String>['key', 'token', 'secret'],
          'storage_substrings': const <String>['credentials', 'oauth'],
          'storage_prefixes': const <String>['local:providers'],
          'argv_secret_flags': <String, dynamic>{
            'substrings': const <String>['token', 'apikey', 'auth'],
            'examples': const <Map<String, dynamic>>[
              <String, dynamic>{'flag': '--token', 'is_secret': true},
              <String, dynamic>{'flag': '--port', 'is_secret': false},
            ],
            'rule': 'secret argv flags are masked at export',
          },
          'rule': 'secret keys are excluded from vault archives',
          'examples': const <Map<String, dynamic>>[
            <String, dynamic>{'key': 'apiKey', 'is_secret': true},
            <String, dynamic>{'key': 'model', 'is_secret': false},
          ],
        };
      case 'vault.archive.collect':
        return _handleVaultArchiveCollect(p);
      case 'vault.archive.inspect':
        return _handleVaultArchiveInspect(p);
      case 'vault.archive.apply':
        return _handleVaultArchiveApply(p);
      case 'sessions.media.scrub':
        final createBackup = p['createBackup'] == true;
        return <String, dynamic>{
          'imagesFound': 0,
          'bytesExtracted': 0,
          'sessionsScanned': _sessions.length,
          if (createBackup) 'backupPath': '/tmp/mock-scrub-backup.db',
        };
      case 'dating_sim.get':
        final charId = (p['character_id'] ?? '').toString().trim();
        return <String, dynamic>{
          'state_json':
              _datingSimStates[charId] ??
              jsonEncode(<String, dynamic>{
                'mood': 0.5,
                'intimacy': 0.2,
                'tension': 0.1,
              }),
        };
      case 'dating_sim.set':
        final charId = _reqStr(p, 'character_id');
        final stateJson = _reqStr(p, 'state_json');
        _datingSimStates[charId] = stateJson;
        return <String, dynamic>{'ok': true};
      case 'dating_sim.evaluate':
        return <String, dynamic>{
          'intimacy': 0.45,
          'tension': 0.15,
          'mood': 0.75,
        };
      case 'dating_sim.generate_narrative':
        _reqStr(p, 'context');
        return <String, dynamic>{
          'subtitle': 'Sunlight catches the edge of the balcony.',
          'choices': const <String>['Smile warmly', 'Ask about the view'],
          'providerId': 'openai',
          'model': 'gpt-4o',
        };
      case 'vision.describe':
        _rejectClientCredentials('vision.describe', p);
        _reqStr(p, 'imageB64');
        _reqStr(p, 'mimeType');
        return <String, dynamic>{
          'caption': 'A mock scene description.',
          'finishReason': 'stop',
          'providerId': (p['providerId'] ?? 'openai').toString(),
          'model': (p['model'] ?? 'gpt-4o').toString(),
        };
      default:
        throw MockRpcFailure('rpc_unknown_method', "unknown rpc method: '$action'");
    }
  }

  // --- Focused verb helpers -------------------------------------------------

  Map<String, dynamic> _handleEventSubscribe(
    Map<String, dynamic> p, {
    required bool subscribe,
  }) {
    final raw = p['topics'];
    if (raw is! List || raw.isEmpty || raw.any((e) => e is! String)) {
      throw const MockRpcFailure(
        'rpc_bad_topics',
        'topics must be a non-empty array of strings',
      );
    }
    for (final t in raw.cast<String>()) {
      if (!supportedEventTopics.contains(t)) {
        throw MockRpcFailure('rpc_bad_topic', "unknown event topic: '$t'");
      }
    }
    if (subscribe) {
      _subscribedTopics.addAll(raw.cast<String>());
    } else {
      _subscribedTopics.removeAll(raw.cast<String>());
    }
    return <String, dynamic>{
      'topics': _subscribedTopics.toList(growable: false),
    };
  }

  Map<String, dynamic> _handleSettingsGet(Map<String, dynamic> p) {
    final section = _reqStr(p, 'section');
    if (secretSettingsSections.contains(section) && !allowActions) {
      throw const MockRpcFailure(
        'rpc_actions_disabled',
        'gateway actions are disabled (set allowActions=true to enable)',
      );
    }
    final Map<String, dynamic> projected;
    if (section == 'mcp') {
      projected = _maskedMcpConfig();
    } else if (section == 'discord') {
      final raw = _settings['discord'] ?? const <String, dynamic>{};
      final token = (raw['token'] ?? '').toString();
      projected = <String, dynamic>{
        for (final e in raw.entries)
          if (e.key != 'token') e.key: e.value,
        'hasToken': token.isNotEmpty,
      };
    } else if (section == 'twitter') {
      final raw = _settings['twitter'] ?? const <String, dynamic>{};
      final apiKey = (raw['apiKey'] ?? '').toString();
      projected = <String, dynamic>{
        for (final e in raw.entries)
          if (e.key != 'apiKey' && e.key != 'apiSecret' && e.key != 'bearerToken')
            e.key: e.value,
        'hasCredentials': apiKey.isNotEmpty,
      };
    } else {
      projected = Map<String, dynamic>.from(
        _settings[section] ?? const <String, dynamic>{},
      );
    }
    return <String, dynamic>{
      'section': section,
      'settings': jsonEncode(projected),
    };
  }

  Map<String, dynamic> _handleSettingsSet(Map<String, dynamic> p) {
    final section = _reqStr(p, 'section');
    final incoming = p['settings'];
    if (incoming is! Map<String, dynamic>) {
      throw const MockRpcFailure('rpc_handler_error', 'missing settings');
    }
    final merged = _mergeMaps(_settings[section] ?? <String, dynamic>{}, incoming);
    _settings[section] = merged;
    if (section == 'chat-provider') {
      _settings['consciousness'] = Map<String, dynamic>.from(merged);
    } else if (section == 'consciousness') {
      _settings['chat-provider'] = Map<String, dynamic>.from(merged);
    }
    scheduleMicrotask(() {
      emitEvent('settings.changed', <String, dynamic>{'section': section});
    });
    return <String, dynamic>{'ok': true};
  }

  Map<String, dynamic> _handleControlStripDispatch(Map<String, dynamic> p) {
    final action = _reqStr(p, 'action');
    final explicit = p['visible'];
    final String section;
    final String key;
    if (action == 'toggle_captions' || action == 'captions') {
      section = 'control-strip';
      key = 'captionOpen';
    } else {
      section = 'stage-window';
      key = 'visible';
    }
    final current = _settings[section]?[key] == true;
    final next = explicit is bool ? explicit : !current;
    _settings[section] = <String, dynamic>{...?_settings[section], key: next};
    scheduleMicrotask(() {
      emitEvent('settings.changed', <String, dynamic>{'section': section});
    });
    return <String, dynamic>{'action': action, 'visible': next};
  }

  Map<String, dynamic> _maskedMcpConfig() {
    final raw = _settings['mcp'] ?? const <String, dynamic>{};
    final masked = <String, dynamic>{};
    for (final entry in raw.entries) {
      final name = entry.key.toString();
      final val = entry.value;
      if (val is Map<String, dynamic>) {
        final copy = Map<String, dynamic>.from(val);
        if (copy.containsKey('token')) {
          copy['hasToken'] = (copy.remove('token') ?? '').toString().isNotEmpty;
        }
        if (copy['env'] is Map) {
          final env = copy['env'] as Map;
          copy['env'] = <String, String>{
            for (final k in env.keys) k.toString(): '***',
          };
        }
        masked[name] = copy;
      }
    }
    return masked;
  }

  Map<String, dynamic> _redactProviderForList(Map<String, dynamic> row) {
    final config = row['config'] is Map<String, dynamic>
        ? _stripSecrets(row['config'] as Map<String, dynamic>)
        : const <String, dynamic>{};
    return <String, dynamic>{
      'id': row['id'],
      'kind': row['kind'],
      'model': row['model'] ?? '',
      'baseUrl': row['baseUrl'] ?? '',
      'enabled': row['enabled'] == true,
      'updatedAt': row['updatedAt'] ?? 0,
      if ((row['instanceId'] ?? '').toString().isNotEmpty)
        'instanceId': row['instanceId'],
      if ((row['label'] ?? '').toString().isNotEmpty) 'label': row['label'],
      'isPrimary': row['isPrimary'] == true,
      'config': config,
    };
  }

  Map<String, dynamic> _stripSecrets(Map<String, dynamic> map) {
    const secretKeys = <String>{
      'apiKey',
      'api_key',
      'token',
      'secret',
      'password',
      'authorization',
    };
    return <String, dynamic>{
      for (final e in map.entries)
        if (!secretKeys.contains(e.key)) e.key: e.value,
    };
  }

  // Keep the floor across deletes: a replacement under the same key must not
  // inherit a grant even if both writes occur in one clock tick.
  int _nextProviderRevision() {
    final now = _nowMs();
    return _lastProviderRevision = now > _lastProviderRevision ? now : _lastProviderRevision + 1;
  }

  static const _invalidReview = MockRpcFailure('rpc_handler_error', 'Account review unavailable.');

  bool _matchesReview(Map<String, dynamic> p, Map<String, dynamic>? row) {
    final revision = p['expectedUpdatedAt'];
    return revision is int && revision > 0 && revision == row?['updatedAt'];
  }

  Map<String, dynamic> _dictationRow(Object? selector) {
    if (selector is! String || selector == 'whisper-local' || !supportsTranscription(selector)) {
      throw _invalidReview;
    }
    final row = _providerRow(selector);
    final revision = row?['updatedAt'];
    if (row == null || row['enabled'] != true || revision is! int || revision <= 0) {
      throw _invalidReview;
    }
    return row;
  }

  String _providerKey(String id, String instanceId) {
    if (id.contains(':') || instanceId.startsWith('$id:') || instanceId != instanceId.trim()) {
      throw const MockRpcFailure('rpc_handler_error', 'invalid provider selector');
    }
    return instanceId.isEmpty || instanceId == '*' ? id : '$id:$instanceId';
  }

  // Only an unqualified family follows the primary. Explicit instances never
  // borrow the default's credentials, even when the selected row is missing.
  Map<String, dynamic>? _providerRow(String selector, [String? instanceId]) {
    if (!isProviderSelector(selector)) {
      throw const MockRpcFailure('rpc_handler_error', 'invalid provider selector');
    }
    final separator = selector.indexOf(':');
    if (separator >= 0) {
      final family = selector.substring(0, separator);
      final key = _providerKey(family, selector.substring(separator + 1));
      if (instanceId != null && key != _providerKey(family, instanceId)) {
        throw const MockRpcFailure('rpc_handler_error', 'conflicting provider selectors');
      }
      return _providers[key];
    }
    if (instanceId != null) return _providers[_providerKey(selector, instanceId)];
    for (final row in _providers.values) {
      if (row['id'] == selector && row['isPrimary'] == true) return row;
    }
    return _providers[selector];
  }

  Map<String, dynamic> _handleProvidersSave(Map<String, dynamic> p) {
    final id = (p['id'] ?? p['providerId'] ?? _nextId('provider')).toString();
    final instanceId = (p['instanceId'] ?? '').toString();
    final key = _providerKey(id, instanceId);
    final previous = _providers[key];
    final kind = p['kind'] ?? previous?['kind'] ?? 'open-ai-compatible';
    if (!supportsChatAccount(id, kind)) {
      throw const MockRpcFailure('rpc_handler_error', 'unsupported provider');
    }
    final config = previous?['config'] as Map<String, dynamic>? ?? <String, dynamic>{};
    if (p['config'] case final Map<String, dynamic> fields) config.addAll(fields);
    if (p['apiKey'] is String && (p['rotateSecrets'] == true || !config.containsKey('apiKey'))) {
      config['apiKey'] = p['apiKey'];
    }
    if (p['baseUrl'] is String) config['base_url'] = p['baseUrl'];
    if (p['model'] is String) config['model'] = p['model'];
    final primary = p['setPrimary'] ?? p['isPrimary'] ?? previous?['isPrimary'] ?? false;
    if (primary == true) {
      for (final row in _providers.values) {
        if (row['id'] == id && row['isPrimary'] == true && row != previous) {
          row['isPrimary'] = false;
          row['updatedAt'] = _nextProviderRevision();
        }
      }
    }
    _providers[key] = <String, dynamic>{
      'id': id,
      'kind': kind,
      'model': (config['model'] ?? '').toString(),
      'baseUrl': (config['base_url'] ?? '').toString(),
      'enabled': p['enabled'] ?? previous?['enabled'] ?? true,
      'updatedAt': _nextProviderRevision(),
      'instanceId': key == id ? '' : instanceId,
      'label': (p['label'] ?? previous?['label'] ?? id).toString(),
      'isPrimary': primary,
      'config': config,
    };
    return <String, dynamic>{'ok': true, 'id': id};
  }

  // As in the gateway, an extra alias or misspelled guard must not turn an
  // exact, reviewed action into an unguarded one.
  (String, String?) _accountSelector(Map<String, dynamic> p, [String? guard]) {
    final id = p['id'] ?? p['providerId'] ?? p['provider_id'];
    final instance = p['instanceId'] ?? p['instance_id'];
    final fields = 1 + (instance == null ? 0 : 1) + (guard != null && p.containsKey(guard) ? 1 : 0);
    if (p.length != fields || id is! String || id.isEmpty) throw _invalidReview;
    if (instance == null) return (id, null);
    if (instance is! String) throw _invalidReview;
    return (id, instance);
  }

  Map<String, dynamic> _handleProvidersDelete(Map<String, dynamic> p) {
    final before = _providers.length;
    if (p.containsKey('expectedProviderId') || p.containsKey('expectedUpdatedAt')) {
      // A guarded request has no selector understood by a pre-guard host.
      final exact = p['expectedProviderId'];
      if (p.length != 2 || exact is! String || !isProviderSelector(exact)) throw _invalidReview;
      final separator = exact.indexOf(':');
      if (separator < 0) throw _invalidReview;
      final key = _providerKey(exact.substring(0, separator), exact.substring(separator + 1));
      if (!_matchesReview(p, _providers[key])) throw _invalidReview;
      _providers.remove(key);
    } else {
      final (id, instance) = _accountSelector(p);
      if (instance == null) {
        _providers.removeWhere((_, row) => row['id'] == id);
      } else {
        _providers.remove(_providerKey(id, instance));
      }
    }
    return <String, dynamic>{'ok': true, 'deleted': _providers.length != before};
  }

  Map<String, dynamic> _handleProvidersGetInstance(Map<String, dynamic> p) {
    final (id, instanceId) = _accountSelector(p, 'dictationReview');
    if (p.containsKey('dictationReview')) {
      if (instanceId != null || p['dictationReview'] != true || !p.containsKey('providerId')) {
        throw _invalidReview;
      }
      final row = _dictationRow(id);
      return <String, dynamic>{
        'id': row['id'],
        'instanceId': row['instanceId'],
        'enabled': row['enabled'],
        'updatedAt': row['updatedAt'],
        'guardedTranscription': true,
      };
    }
    final row = _providerRow(id, instanceId);
    if (row == null) {
      throw MockRpcFailure('rpc_handler_error', 'provider not found: $id');
    }
    return <String, dynamic>{
      'id': row['id'],
      'kind': row['kind'],
      'config': _stripSecrets(
        row['config'] is Map<String, dynamic>
            ? row['config'] as Map<String, dynamic>
            : const <String, dynamic>{},
      ),
      'enabled': row['enabled'] == true,
      'updatedAt': row['updatedAt'] ?? 0,
      'instanceId': row['instanceId'] ?? '',
      'label': row['label'] ?? row['id'],
      'isPrimary': row['isPrimary'] == true,
    };
  }

  Map<String, dynamic> _handleProvidersValidate(Map<String, dynamic> p) {
    final defId = (p['definitionId'] ?? '').toString();
    final instId = p['instanceId']?.toString();
    final row = _providerRow(defId, instId);
    final config = row?['config'];
    final hasCreds =
        config is Map &&
        ((config['apiKey'] ?? config['api_key'] ?? '').toString().isNotEmpty);
    return <String, dynamic>{
      'valid': row != null,
      'reason': row != null ? 'ok' : 'provider not configured',
      'hasCredentials': hasCreds,
      'cached': p['force'] != true,
    };
  }

  Map<String, dynamic> _handleProvidersVoices(Map<String, dynamic> p) {
    final pid = _reqStr(p, 'providerId');
    return <String, dynamic>{
      'provider': pid,
      'voices': <Map<String, dynamic>>[
        <String, dynamic>{
          'id': 'af_heart',
          'name': 'Heart',
          'provider': pid,
          'gender': 'female',
          'compatibleModels': const <String>['kokoro-v1'],
          'languages': const <Map<String, dynamic>>[
            <String, dynamic>{'code': 'en-US', 'title': 'English (US)'},
          ],
        },
      ],
    };
  }

  Map<String, dynamic> _handleProvidersCapabilities(Map<String, dynamic> p) {
    final pid = _reqStr(p, 'providerId');
    final isSpeech = pid == 'kokoro-local' || pid.contains('tts');
    return <String, dynamic>{
      'providerId': pid,
      'label': pid,
      'category': isSpeech ? 'speech' : 'chat',
      'tasks': isSpeech ? const <String>['tts'] : const <String>['chat'],
      'chat': !isSpeech,
      'streaming': !isSpeech,
      'tools': !isSpeech,
      'modelsEndpoint': !isSpeech,
      'speechSynthesize': isSpeech,
      'requiresApiKey': pid != 'kokoro-local',
      if (!isSpeech) 'baseUrl': 'https://api.openai.com/v1',
      if (!isSpeech) 'defaultModel': 'gpt-4o',
    };
  }

  Map<String, dynamic> _handleVoiceDesignsSave(Map<String, dynamic> p) {
    final pid = _reqStr(p, 'providerId');
    final raw = p['design'];
    if (raw is! Map<String, dynamic>) {
      throw const MockRpcFailure('rpc_handler_error', 'missing design');
    }
    final id = (raw['id'] ?? _nextId('vd')).toString();
    final saved = <String, dynamic>{
      'id': id,
      'name': (raw['name'] ?? id).toString(),
      'designPrompt': (raw['designPrompt'] ?? '').toString(),
      'provider': pid,
    };
    final list = _voiceDesigns.putIfAbsent(pid, () => <Map<String, dynamic>>[]);
    list.removeWhere((d) => d['id'] == id);
    list.add(saved);
    scheduleMicrotask(() {
      emitEvent('settings.changed', <String, dynamic>{'section': 'voices'});
    });
    return <String, dynamic>{'ok': true, 'design': saved};
  }

  Map<String, dynamic> _handleVoiceDesignsDelete(Map<String, dynamic> p) {
    final pid = _reqStr(p, 'providerId');
    final id = _reqStr(p, 'id');
    final list = _voiceDesigns[pid];
    var deleted = false;
    if (list != null) {
      final before = list.length;
      list.removeWhere((d) => d['id'] == id);
      deleted = list.length < before;
    }
    scheduleMicrotask(() {
      emitEvent('settings.changed', <String, dynamic>{'section': 'voices'});
    });
    return <String, dynamic>{'ok': true, 'deleted': deleted};
  }

  Map<String, dynamic> _handleLlmComplete(Map<String, dynamic> p) {
    _rejectClientCredentials('llm.complete', p);
    final wantsJson = p['responseFormat'] == 'json';
    final text = wantsJson ? '{"ok":true}' : 'Mock completion response.';
    return <String, dynamic>{
      'text': text,
      if (wantsJson) 'json': <String, dynamic>{'ok': true},
      'finishReason': 'stop',
      'providerId': (p['providerId'] ?? 'openai').toString(),
      'model': (p['model'] ?? 'gpt-4o').toString(),
    };
  }

  Map<String, dynamic> _stickerInfoOnly(Map<String, dynamic> s) =>
      <String, dynamic>{
        'id': s['id'],
        'name': s['name'],
        'size': s['size'],
        'createdAt': s['createdAt'],
        'updatedAt': s['updatedAt'],
      };

  Map<String, dynamic> _handleStickersPut(Map<String, dynamic> p) {
    final id = _reqStr(p, 'id');
    final name = _reqStr(p, 'name');
    final dataB64 = _reqStr(p, 'dataB64');
    final now = _nowMs();
    final existing = _stickers[id];
    final decodedLen = base64Decode(dataB64).length;
    final row = <String, dynamic>{
      'id': id,
      'name': name,
      'dataB64': dataB64,
      'size': decodedLen,
      'createdAt': existing?['createdAt'] ?? now,
      'updatedAt': now,
    };
    _stickers[id] = row;
    return <String, dynamic>{'ok': true, 'sticker': _stickerInfoOnly(row)};
  }

  Map<String, dynamic> _handleCardsList(Map<String, dynamic> p) {
    final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 50;
    final offset = (p['cursor'] is int) ? p['cursor'] as int : 0;
    final all = _cards.values.toList(growable: false);
    final slice = all.skip(offset).take(limit).toList(growable: false);
    final truncated = offset + slice.length < all.length;
    return <String, dynamic>{
      'cards': slice
          .map((c) => <String, dynamic>{'id': c['id'], 'name': c['name']})
          .toList(growable: false),
      'truncated': truncated,
      if (truncated) 'cursor': offset + slice.length,
    };
  }

  Map<String, dynamic> _handleCardsCreate(
    Map<String, dynamic> p, {
    required bool commitOnboarding,
  }) {
    final name = _reqStr(p, 'name');
    final doc = p['document'];
    if (doc is! Map<String, dynamic>) {
      throw const MockRpcFailure('rpc_handler_error', 'missing document');
    }
    final id = _nextId('card');
    final now = _nowMs();
    _cards[id] = <String, dynamic>{
      'id': id,
      'name': name,
      'document': _deepCopy(doc),
      'updatedAt': now,
    };
    _cardMeta[id] = (liked: false, bookmarked: false);
    if (commitOnboarding) {
      _settings['onboarding'] = <String, dynamic>{
        ...?_settings['onboarding'],
        'completed': true,
        'starterCardId': id,
      };
      scheduleMicrotask(() {
        emitEvent('settings.changed', <String, dynamic>{'section': 'onboarding'});
      });
    }
    return <String, dynamic>{'id': id, 'name': name};
  }

  Map<String, dynamic> _handleCardsImport(Map<String, dynamic> p) {
    Map<String, dynamic> doc;
    if (p['card'] is Map<String, dynamic>) {
      doc = _deepCopy(p['card'] as Map<String, dynamic>);
    } else if (p['pngBase64'] is String) {
      doc = <String, dynamic>{
        'spec': 'chara_card_v2',
        'data': <String, dynamic>{'name': 'Imported PNG Card'},
      };
    } else {
      throw const MockRpcFailure('rpc_handler_error', 'missing card or pngBase64');
    }
    final dataMap = doc['data'] is Map<String, dynamic>
        ? doc['data'] as Map<String, dynamic>
        : doc;
    final baseName = (dataMap['name'] ?? 'Imported Card').toString();
    final duplicate = _cards.values.any((c) => c['name'] == baseName);
    final name = duplicate ? '$baseName (copy)' : baseName;
    final id = _nextId('card');
    _cards[id] = <String, dynamic>{
      'id': id,
      'name': name,
      'document': doc,
      'updatedAt': _nowMs(),
    };
    _cardMeta[id] = (liked: false, bookmarked: false);
    return <String, dynamic>{'id': id, 'name': name, 'renamed': duplicate};
  }

  Map<String, dynamic> _handleCardsUpdate(Map<String, dynamic> p) {
    final id = _reqStr(p, 'id');
    final existing = _cards[id];
    if (existing == null) {
      throw MockRpcFailure('rpc_handler_error', 'card not found: $id');
    }
    final doc = p['document'];
    if (doc is! Map<String, dynamic>) {
      throw const MockRpcFailure('rpc_handler_error', 'missing document');
    }
    final nextName =
        (p['name'] is String && (p['name'] as String).isNotEmpty)
        ? p['name'] as String
        : existing['name'] as String;
    existing['name'] = nextName;
    existing['document'] = _deepCopy(doc);
    existing['updatedAt'] = _nowMs();
    return <String, dynamic>{'updated': true};
  }

  Map<String, dynamic> _handleCardsOutfitsSet(Map<String, dynamic> p) {
    final id = _reqStr(p, 'id');
    final existing = _cards[id];
    if (existing == null) {
      throw MockRpcFailure('rpc_handler_error', 'card not found: $id');
    }
    final rawOutfits = p['outfits'];
    if (rawOutfits is! List ||
        rawOutfits.any((item) => item is! Map<String, dynamic>)) {
      throw const MockRpcFailure(
        'rpc_handler_error',
        'outfits must be an array of objects',
      );
    }
    final outfits = rawOutfits
        .cast<Map<String, dynamic>>()
        .map(_deepCopy)
        .toList(growable: false);
    final doc = existing['document'] as Map<String, dynamic>;
    final target = doc['data'] is Map<String, dynamic>
        ? doc['data'] as Map<String, dynamic>
        : doc;
    final extensions = (target['extensions'] is Map<String, dynamic>)
        ? target['extensions'] as Map<String, dynamic>
        : (target['extensions'] = <String, dynamic>{});
    final airi = (extensions['airi'] is Map<String, dynamic>)
        ? extensions['airi'] as Map<String, dynamic>
        : (extensions['airi'] = <String, dynamic>{});
    airi['outfits'] = outfits;
    existing['updatedAt'] = _nowMs();
    return <String, dynamic>{'id': id, 'outfits': outfits};
  }

  Map<String, dynamic> _handleChatSend(Map<String, dynamic> p) {
    final sid = _reqStr(p, 'sessionId');
    final content = _reqStr(p, 'content');
    final now = _nowMs();
    _sessions.putIfAbsent(
      sid,
      () => <String, dynamic>{
        'id': sid,
        'title': 'New chat',
        'created_at': now,
        'updated_at': now,
        'metadata': <String, dynamic>{},
      },
    );
    final history = _messagesBySession.putIfAbsent(
      sid,
      () => <Map<String, dynamic>>[],
    );
    history.add(<String, dynamic>{
      'id': _nextId('msg'),
      'sessionId': sid,
      'role': 'user',
      'content': content,
      'createdAt': now,
      'metadata': <String, dynamic>{},
    });
    final assistantMsgId = _nextId('msg');
    final replyText = nextChatReply;
    history.add(<String, dynamic>{
      'id': assistantMsgId,
      'sessionId': sid,
      'role': 'assistant',
      'content': replyText,
      'createdAt': now + 1,
      'metadata': <String, dynamic>{},
    });
    _sessions[sid]!['updated_at'] = now + 1;
    _inFlightChatSessions.add(sid);

    // Stream partial + final token.delta AND parse <|ACT:kind:tag:intensity|>
    // into emotion.tag events asynchronously after the ack reply.
    scheduleMicrotask(() {
      if (!_inFlightChatSessions.remove(sid)) return;
      final split = replyText.length ~/ 2;
      final first = replyText.substring(0, split);
      final second = replyText.substring(split);
      emitEvent('token.delta', <String, dynamic>{
        'session_id': sid,
        'message_id': assistantMsgId,
        'delta': first,
        'index': 0,
        'final': false,
      });
      final actMatch = RegExp(
        r'<\|ACT:([a-zA-Z0-9_]+):([a-zA-Z0-9_]+)(?::([0-9.]+))?\|>',
      ).firstMatch(replyText);
      if (actMatch != null) {
        emitEvent('emotion.tag', <String, dynamic>{
          'session_id': sid,
          'actor_id': 'character-default',
          'kind': actMatch.group(1)!,
          'tag': actMatch.group(2)!,
          'intensity': double.tryParse(actMatch.group(3) ?? '') ?? 0.8,
          'duration_ms': 2500,
        });
      }
      emitEvent('token.delta', <String, dynamic>{
        'session_id': sid,
        'message_id': assistantMsgId,
        'delta': second,
        'index': 1,
        'final': true,
        'reason': 'complete',
      });
    });

    return <String, dynamic>{
      'sessionId': sid,
      'messageId': assistantMsgId,
      'accepted': true,
    };
  }

  Map<String, dynamic> _handleChatCancel(Map<String, dynamic> p) {
    final sid = (p['sessionId'] ?? p['session_id'] ?? '').toString();
    final wasInFlight = _inFlightChatSessions.remove(sid);
    if (sid.isNotEmpty) {
      scheduleMicrotask(() {
        emitEvent('token.delta', <String, dynamic>{
          'session_id': sid,
          'message_id': 'cancelled-$sid',
          'delta': '',
          'index': 0,
          'final': true,
          'reason': 'cancelled',
        });
      });
    }
    return <String, dynamic>{'cancelled': wasInFlight || sid.isNotEmpty};
  }

  Map<String, dynamic> _handleChatHistory(Map<String, dynamic> p) {
    final sid = (p['session_id'] ?? p['sessionId'] ?? '').toString();
    if (sid.isEmpty) {
      throw const MockRpcFailure('rpc_handler_error', 'missing session_id');
    }
    final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 50;
    final all = _messagesBySession[sid] ?? const <Map<String, dynamic>>[];
    final start = all.length > limit ? all.length - limit : 0;
    final page = all.sublist(start);
    final truncated = start > 0;
    return <String, dynamic>{
      'messages': page,
      'truncated': truncated,
      if (truncated && page.isNotEmpty)
        'cursor': <String, dynamic>{
          'createdAt': page.first['createdAt'],
          'rowId': start,
        },
    };
  }

  Map<String, dynamic> _handleStmmUpsert(Map<String, dynamic> p) {
    final blocks = p['blocks'];
    if (blocks is! List || blocks.isEmpty) {
      throw const MockRpcFailure('rpc_handler_error', 'missing blocks');
    }
    for (final raw in blocks) {
      if (raw is! Map<String, dynamic>) continue;
      final id = (raw['id'] ?? _nextId('stmm')).toString();
      _stmmSummaries[id] = <String, dynamic>{
        'id': id,
        'day': (raw['day'] ?? '2026-01-01').toString(),
        'content': (raw['content'] ?? '').toString(),
        'source_session_ids':
            raw['sourceSessionIds'] ?? raw['source_session_ids'] ?? const <String>[],
        'token_estimate': raw['tokenEstimate'] ?? raw['token_estimate'] ?? 0,
        'created_at': raw['createdAt'] ?? raw['created_at'] ?? _nowMs(),
      };
    }
    return <String, dynamic>{'upserted': blocks.length};
  }

  Map<String, dynamic> _handleJournalAppend(Map<String, dynamic> p) {
    final content = _reqStr(p, 'content');
    final kind = (p['kind'] ?? 'note').toString();
    final charId = p['character_id']?.toString();
    final univId = p['universe_id']?.toString();
    final now = _nowMs();
    final id = _nextId('jrnl');
    _journalEntries.insert(0, <String, dynamic>{
      'id': id,
      'kind': kind,
      'content': content,
      'created_at': now,
      'updated_at': now,
      'character_id': charId,
      'universe_id': univId,
    });
    return <String, dynamic>{
      'id': id,
      'character_id': charId,
      'universe_id': univId,
    };
  }

  Map<String, dynamic> _handleJournalSearch(Map<String, dynamic> p) {
    final q = (p['query'] ?? '').toString().toLowerCase();
    final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 50;
    final charId = p['character_id']?.toString();
    final univId = p['universe_id']?.toString();
    final filtered = _journalEntries
        .where((e) {
          if (charId != null && e['character_id'] != charId) return false;
          if (univId != null && e['universe_id'] != univId) return false;
          if (q.isEmpty) return true;
          return (e['content'] ?? '').toString().toLowerCase().contains(q);
        })
        .take(limit)
        .toList(growable: false);
    return <String, dynamic>{'entries': filtered, 'truncated': false};
  }

  Map<String, dynamic> _handleEventLogAppend(Map<String, dynamic> p) {
    final entry = <String, dynamic>{
      'id': _nextId('ev'),
      'tsMs': _nowMs(),
      'category': (p['category'] ?? 'system').toString(),
      'type': (p['type'] ?? 'info').toString(),
      'source': (p['source'] ?? 'mock').toString(),
      'textSummary': (p['textSummary'] ?? '').toString(),
      if (p['autonomous'] != null) 'autonomous': p['autonomous'],
      if (p['payload'] != null) 'payload': p['payload'],
      if (p['inspectable'] != null) 'inspectable': p['inspectable'],
    };
    _eventLog.add(entry);
    if (_eventLog.length > 500) _eventLog.removeAt(0);
    return entry;
  }

  Map<String, dynamic> _handleEchoUpsert(Map<String, dynamic> p) {
    final id = _reqStr(p, 'id');
    final charId = _reqStr(p, 'character_id');
    final univId =
        (p['universe_id'] ?? p['universeId'])?.toString().trim();
    final chipJson = (p['chip_json'] ?? '').toString();
    _echoChips[id] = <String, dynamic>{
      'id': id,
      'character_id': charId,
      if (univId != null && univId.isNotEmpty) 'universe_id': univId,
      'chip_json': chipJson,
    };
    return <String, dynamic>{'ok': true};
  }

  Map<String, dynamic> _handleSessionsList(Map<String, dynamic> p) {
    final limit = (p['limit'] is num) ? (p['limit'] as num).toInt() : 50;
    final offset = (p['cursor'] is int) ? p['cursor'] as int : 0;
    final all = _sessions.values.toList(growable: false);
    final slice = all.skip(offset).take(limit).toList(growable: false);
    final truncated = offset + slice.length < all.length;
    return <String, dynamic>{
      'sessions': slice,
      'truncated': truncated,
      if (truncated) 'cursor': offset + slice.length,
    };
  }

  Map<String, dynamic> _handleSessionsCreate(Map<String, dynamic> p) {
    final id = _nextId('sess');
    final now = _nowMs();
    final rawTitle = (p['title'] ?? '').toString().trim();
    final title = rawTitle.isEmpty ? 'New chat' : rawTitle;
    final meta = p['metadata'] is Map<String, dynamic>
        ? Map<String, dynamic>.from(p['metadata'] as Map<String, dynamic>)
        : <String, dynamic>{};
    if (p['characterId'] is String) meta['characterId'] = p['characterId'];
    if (p['universeId'] is String) meta['universeId'] = p['universeId'];
    _sessions[id] = <String, dynamic>{
      'id': id,
      'title': title,
      'created_at': now,
      'updated_at': now,
      'metadata': meta,
    };
    _messagesBySession.putIfAbsent(id, () => <Map<String, dynamic>>[]);
    return <String, dynamic>{
      'sessionId': id,
      'title': title,
      'createdAt': now,
      'updatedAt': now,
      'metadata': meta,
    };
  }

  Map<String, dynamic> _handleSessionsExport(Map<String, dynamic> p) {
    final sid = _reqStr(p, 'session_id');
    final sess = _sessions[sid];
    if (sess == null) {
      throw MockRpcFailure('rpc_handler_error', 'session not found: $sid');
    }
    final lines = <String>[
      jsonEncode(<String, dynamic>{'type': 'session', ...sess}),
      for (final m in _messagesBySession[sid] ?? const <Map<String, dynamic>>[])
        jsonEncode(<String, dynamic>{'type': 'message', ...m}),
    ];
    return <String, dynamic>{'jsonl': lines.join('\n')};
  }

  Map<String, dynamic> _handleSessionsImport(Map<String, dynamic> p) {
    final jsonl = _reqStr(p, 'jsonl');
    final lines = jsonl.split('\n').where((l) => l.trim().isNotEmpty).toList();
    if (lines.isEmpty) {
      throw const MockRpcFailure('rpc_handler_error', 'empty jsonl');
    }
    final now = _nowMs();
    String? sid;
    for (final line in lines) {
      final obj = jsonDecode(line);
      if (obj is! Map<String, dynamic>) continue;
      if (obj['type'] == 'session') {
        sid = (obj['id'] ?? _nextId('sess')).toString();
        _sessions[sid] = <String, dynamic>{
          'id': sid,
          'title': (obj['title'] ?? 'Imported chat').toString(),
          'created_at': obj['created_at'] ?? now,
          'updated_at': now,
          'metadata': obj['metadata'] is Map<String, dynamic>
              ? obj['metadata']
              : <String, dynamic>{},
        };
        _messagesBySession.putIfAbsent(sid, () => <Map<String, dynamic>>[]);
      } else if (obj['type'] == 'message') {
        final target = sid ?? (obj['sessionId'] ?? _nextId('sess')).toString();
        _messagesBySession
            .putIfAbsent(target, () => <Map<String, dynamic>>[])
            .add(obj);
      }
    }
    return <String, dynamic>{'status': 'applied', 'revision': now};
  }

  Map<String, dynamic> _handleSessionsFork(Map<String, dynamic> p) {
    final sid = _reqStr(p, 'session_id');
    final source = _sessions[sid];
    if (source == null) {
      throw MockRpcFailure('rpc_handler_error', 'session not found: $sid');
    }
    final newId = _nextId('sess');
    final now = _nowMs();
    final msgs = _messagesBySession[sid] ?? const <Map<String, dynamic>>[];
    final atIndex = p['at_index'] is num
        ? (p['at_index'] as num).toInt().clamp(0, msgs.length)
        : msgs.length;
    _sessions[newId] = <String, dynamic>{
      'id': newId,
      'title': '${source['title']} (fork)',
      'created_at': now,
      'updated_at': now,
      'metadata': _deepCopy(source['metadata'] ?? const <String, dynamic>{}),
    };
    _messagesBySession[newId] = msgs
        .take(atIndex)
        .map(
          (m) => <String, dynamic>{
            ...m,
            'id': _nextId('msg'),
            'sessionId': newId,
          },
        )
        .toList();
    return <String, dynamic>{'session_id': newId};
  }

  Map<String, dynamic> _handleSessionsActivate(Map<String, dynamic> p) {
    final requested = p['session_id']?.toString();
    if (requested != null && requested.isNotEmpty) {
      if (!_sessions.containsKey(requested)) {
        throw MockRpcFailure('rpc_handler_error', 'session not found: $requested');
      }
      _activeSessionId = requested;
    } else if (_activeSessionId == null ||
        !_sessions.containsKey(_activeSessionId)) {
      _activeSessionId = _sessions.keys.isNotEmpty
          ? _sessions.keys.first
          : (_handleSessionsCreate(const <String, dynamic>{})['sessionId']
                as String);
    }
    return <String, dynamic>{'ok': true, 'session_id': _activeSessionId};
  }

  Map<String, dynamic> _handleSessionsMetaSet(
    Map<String, dynamic> p, {
    required String key,
    required String metaKey,
  }) {
    final sid = _reqStr(p, 'session_id');
    final val = _reqStr(p, key);
    final sess = _sessions[sid];
    if (sess == null) {
      throw MockRpcFailure('rpc_handler_error', 'session not found: $sid');
    }
    final meta = sess['metadata'] is Map<String, dynamic>
        ? sess['metadata'] as Map<String, dynamic>
        : (sess['metadata'] = <String, dynamic>{});
    meta[metaKey] = val;
    sess['updated_at'] = _nowMs();
    return <String, dynamic>{'ok': true, 'session_id': sid, key: val};
  }

  Map<String, dynamic> _handleSessionsAutoTitle(Map<String, dynamic> p) {
    final sid = _reqStr(p, 'session_id');
    final sess = _sessions[sid];
    if (sess == null) {
      throw MockRpcFailure('rpc_handler_error', 'session not found: $sid');
    }
    final msgs = _messagesBySession[sid] ?? const <Map<String, dynamic>>[];
    final first = msgs.isNotEmpty
        ? (msgs.first['content'] ?? 'New chat').toString().trim()
        : 'New chat';
    final title = first.length > 40 ? first.substring(0, 40) : first;
    sess['title'] = title;
    return <String, dynamic>{'ok': true, 'session_id': sid, 'title': title};
  }

  Map<String, dynamic> _handleAcpCreateSession(Map<String, dynamic> p) {
    final sid = _nextId('acp');
    final now = _nowMs();
    _acpSessions[sid] = <String, dynamic>{
      'sessionId': sid,
      'command': (p['command'] ?? 'mock-acp').toString(),
      'cwd': (p['cwd'] ?? '/tmp').toString(),
      'modeId': 'code',
      'configOptions': <String, dynamic>{},
      'updatedAt': now,
    };
    scheduleMicrotask(() {
      emitEvent('acp.event', <String, dynamic>{
        'kind': 'update',
        'sessionId': sid,
        'updateKind': 'session_created',
        'text': 'session ready',
      });
    });
    return <String, dynamic>{'sessionId': sid};
  }

  Map<String, dynamic> _handleAcpRunOrPrompt(
    Map<String, dynamic> p, {
    required bool isRun,
  }) {
    final prompt = _reqStr(p, 'prompt');
    final sid = (p['session_id'] is String && (p['session_id'] as String).isNotEmpty)
        ? p['session_id'] as String
        : _nextId('acp');
    _acpSessions.putIfAbsent(
      sid,
      () => <String, dynamic>{
        'sessionId': sid,
        'command': (p['command'] ?? 'mock-acp').toString(),
        'cwd': (p['cwd'] ?? '/tmp').toString(),
        'modeId': 'code',
        'configOptions': <String, dynamic>{},
        'updatedAt': _nowMs(),
      },
    );
    final policy = (p['permission_policy'] ?? 'auto-all').toString();
    final finalText = 'mock-acp-reply:$prompt';

    scheduleMicrotask(() {
      if (policy == 'prompt' && emitAcpPermissionOnPromptPolicy) {
        final reqId = _nextId('perm');
        _acpPendingPermissions[reqId] = <String, dynamic>{'sessionId': sid};
        emitEvent('acp.event', <String, dynamic>{
          'kind': 'permission',
          'sessionId': sid,
          'requestId': reqId,
          'toolCall': <String, dynamic>{
            'kind': 'read',
            'toolCallId': 'tc-$reqId',
          },
          'options': <Map<String, dynamic>>[
            <String, dynamic>{
              'optionId': 'allow-1',
              'name': 'Allow once',
              'kind': 'allow_once',
            },
          ],
        });
      }
      emitEvent('acp.event', <String, dynamic>{
        'kind': 'update',
        'sessionId': sid,
        'updateKind': 'agent_message_chunk',
        'text': finalText,
      });
    });

    return <String, dynamic>{
      'sessionId': sid,
      'stopReason': 'end_turn',
      'finalText': finalText,
      'updateCount': 1,
      'updates': <Map<String, dynamic>>[
        <String, dynamic>{
          'updateKind': 'agent_message_chunk',
          'text': finalText,
        },
      ],
    };
  }

  Map<String, dynamic> _handleAcpLoadOrResume(Map<String, dynamic> p) {
    final sid = _reqStr(p, 'session_id');
    final session = _acpSessions.putIfAbsent(
      sid,
      () => <String, dynamic>{
        'sessionId': sid,
        'cwd': (p['cwd'] ?? '/tmp').toString(),
        'modeId': 'code',
        'configOptions': <String, dynamic>{},
        'updatedAt': _nowMs(),
      },
    );
    scheduleMicrotask(() {
      emitEvent('acp.event', <String, dynamic>{
        'kind': 'update',
        'sessionId': sid,
        'updateKind': 'agent_message_chunk',
        'text': 'replayed update',
      });
    });
    return <String, dynamic>{
      'sessionId': sid,
      'updateCount': 1,
      'updates': <Map<String, dynamic>>[
        <String, dynamic>{
          'updateKind': 'agent_message_chunk',
          'text': 'replayed update',
        },
      ],
      'modes': <String, dynamic>{
        'currentModeId': session['modeId'] ?? 'code',
        'availableModes': <Map<String, dynamic>>[
          <String, dynamic>{
            'id': 'code',
            'name': 'Code',
            'description': 'Default coding mode',
          },
        ],
      },
      'configOptions': const <Object?>[],
    };
  }

  Map<String, dynamic> _handleVaultArchiveCollect(Map<String, dynamic> p) {
    final raw = p['domains'];
    if (raw is! List || raw.isEmpty) {
      throw const MockRpcFailure('rpc_handler_error', 'missing domains');
    }
    final domains = raw.cast<String>().toList(growable: false);
    final payload = jsonEncode(<String, dynamic>{
      'format': 'airi-vault',
      'version': 1,
      'createdAt': _nowMs(),
      'domains': domains,
      'sessionCount': _sessions.length,
      'messageCount': _messagesBySession.values.fold<int>(
        0,
        (s, l) => s + l.length,
      ),
      'companionNames': _cards.values
          .map((c) => c['name'].toString())
          .toList(growable: false),
    });
    final bytes = utf8.encode(payload);
    return <String, dynamic>{
      'archive': base64Encode(bytes),
      'bytes': bytes.length,
      'domains': domains,
    };
  }

  Map<String, dynamic> _handleVaultArchiveInspect(Map<String, dynamic> p) {
    final archive = _reqStr(p, 'archive');
    Map<String, dynamic> decoded;
    try {
      decoded = jsonDecode(utf8.decode(base64Decode(archive)))
          as Map<String, dynamic>;
    } on Object {
      throw const MockRpcFailure('rpc_handler_error', 'invalid archive payload');
    }
    final rawDomains = (decoded['domains'] as List? ?? const <Object?>[])
        .map((d) => <String, dynamic>{'name': d.toString(), 'count': 1})
        .toList(growable: false);
    return <String, dynamic>{
      'format': (decoded['format'] ?? 'airi-vault').toString(),
      'version': (decoded['version'] is num)
          ? (decoded['version'] as num).toInt()
          : 1,
      'createdAt': decoded['createdAt'] ?? _nowMs(),
      'includesSecrets': false,
      'domains': rawDomains,
      'sessionCount': (decoded['sessionCount'] is num)
          ? (decoded['sessionCount'] as num).toInt()
          : 0,
      'messageCount': (decoded['messageCount'] is num)
          ? (decoded['messageCount'] as num).toInt()
          : 0,
      'companionNames': (decoded['companionNames'] as List? ?? const <Object?>[])
          .map((e) => e.toString())
          .toList(growable: false),
    };
  }

  Map<String, dynamic> _handleVaultArchiveApply(Map<String, dynamic> p) {
    final inspected = _handleVaultArchiveInspect(p);
    final applied = (inspected['domains'] as List<Map<String, dynamic>>)
        .map((d) => d['name'].toString())
        .toList(growable: false);
    return <String, dynamic>{
      'sessionsInserted': inspected['sessionCount'],
      'sessionsSkipped': 0,
      'messagesInserted': inspected['messageCount'],
      'messagesSkipped': 0,
      'summariesInserted': 0,
      'journalEntriesInserted': 0,
      'applied': applied,
      'notApplied': const <String>[],
    };
  }

  // --- Utilities ------------------------------------------------------------

  static String _reqStr(Map<String, dynamic> p, String key) {
    final v = p[key];
    if (v is! String || v.isEmpty) {
      throw MockRpcFailure('rpc_handler_error', 'missing $key');
    }
    return v;
  }

  static void _rejectClientCredentials(String action, Map<String, dynamic> p) {
    if (p.containsKey('apiKey') ||
        p.containsKey('api_key') ||
        p.containsKey('baseUrl') ||
        p.containsKey('base_url')) {
      throw MockRpcFailure(
        'rpc_handler_error',
        '$action: client-supplied credentials are not accepted',
      );
    }
  }

  static Map<String, dynamic> _mergeMaps(
    Map<String, dynamic> base,
    Map<String, dynamic> patch,
  ) {
    final out = Map<String, dynamic>.from(base);
    for (final entry in patch.entries) {
      final cur = out[entry.key];
      if (cur is Map<String, dynamic> && entry.value is Map<String, dynamic>) {
        out[entry.key] = _mergeMaps(cur, entry.value as Map<String, dynamic>);
      } else {
        out[entry.key] = entry.value;
      }
    }
    return out;
  }

  static Map<String, dynamic> _deepCopy(Object? value) {
    if (value is Map) {
      return jsonDecode(jsonEncode(value)) as Map<String, dynamic>;
    }
    return <String, dynamic>{};
  }
}
