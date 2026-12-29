// SPDX-License-Identifier: MIT

// Thin orchestration layer. The daemon is the ONLY owner of core state; this
// client holds view state (connection status, last health snapshot) and nothing
// else. See docs/design-daemon-client.md decision 1 and
// docs/design-flutter-godot-pivot.md invariant 1.

import 'dart:async';
import 'dart:convert';
import 'dart:developer' as developer;

import '../connection/connection_settings.dart';
import '../features/providers/provider_policy.dart';
import 'direct_websocket_transport.dart';
import 'protocol.dart';
import 'reconnect_policy.dart';
import 'rpc.dart';
import 'transport.dart';

export 'protocol.dart'
    show
        AcpEventData,
        EventTopic,
        GatewayEventFrame,
        PresenceChangedData,
        ServerFrame,
        ServerFrameKind,
        StatusChangedData,
        encodeAuthFrame,
        encodeModuleAuthFrame,
        encodePingFrame,
        kProtocolId,
        parseEventPayload;
export 'reconnect_policy.dart' show ReconnectPolicy;
export 'rpc.dart' show CoreStatus, RpcError, RpcReply, RpcRequest;
export 'transport.dart'
    show DaemonTransport, DaemonTransportFactory, TransportClosed;

// The channel bounds the entire UTF-8 WebSocket message, not just its audio.
const _maxTranscriptionFrame = 1 << 20;

/// Coarse pre-encoding limit. JSON and metadata must also fit the frame.
const maxTranscriptionClipBytes = _maxTranscriptionFrame ~/ 4 * 3;

const _oversizeTranscription = DaemonClientException(
  kind: DaemonFailureKind.protocol,
  code: 'transcription_frame_too_large',
  message: 'Transcription exceeds the 1 MiB request limit. Shorten the clip or model name.',
);

// Mirror anima_stt::stt::openai::is_local_model_path. A slash or filename
// suffix alone is valid in a hosted model name (e.g. organization/model.bin).
final _localTranscriptionPath = RegExp(
  r'^(?:/|\./|\.\./|~/|[a-z]:/|file:)|\\',
  caseSensitive: false,
);

/// Shared before recording consent and again before audio dispatch. Errors
/// deliberately do not include a model path or account details.
String? transcriptionSelectionError(String providerId, String? model) {
  if (!supportsTranscription(providerId)) {
    return 'Choose a supported transcription provider in Hearing.';
  }
  if (providerId.trim() != 'whisper-local' &&
      model != null && _localTranscriptionPath.hasMatch(model.trim())) {
    return 'Choose a hosted model in Hearing instead of a local file.';
  }
  return null;
}

/// The only account details needed for one cloud microphone grant.
typedef DictationAccount = ({String selector, int updatedAt});

const _invalidDictationAccount = DaemonClientException(
  kind: DaemonFailureKind.protocol,
  message: 'Could not verify the transcription account.',
);

// Never redact or trim an identity into a different account on a consent
// prompt. Reject control characters, direction overrides and credential text.
final _unsafeConsentText = RegExp(
  r'[\x00-\x1f\x7f-\x9f\u061c\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]'
  r'|://|\b(?:sk-|ghp_|bearer\s+)\S+|(?:api[_-]?key|token|password)\s*=',
  caseSensitive: false,
);

/// Reject unsafe microphone or account text instead of hiding part of the
/// identity the user is being asked to approve.
bool isSafeDictationLabel(String label) => !_unsafeConsentText.hasMatch(label);

bool _matchesDictationAccount(String? original, String? exact, int? updatedAt) {
  if (original == null || exact == null || updatedAt == null || updatedAt <= 0) return false;
  final separator = exact.indexOf(':');
  return separator > 0 &&
      (original == exact || original == exact.substring(0, separator)) &&
      supportsTranscription(exact) &&
      isSafeDictationLabel(exact);
}

bool _transcriptionFrameFits(String frame) {
  // Dart length is UTF-16 units. Each costs one to three UTF-8 bytes. Count
  // only the excess for large frames without allocating another audio copy.
  if (frame.length <= _maxTranscriptionFrame ~/ 3) return true;
  var remaining = _maxTranscriptionFrame - frame.length;
  if (remaining < 0) return false;
  for (final rune in frame.runes) {
    if (rune < 0x80) continue;
    // A supplementary scalar takes four bytes but already counted two units.
    remaining -= rune < 0x800 ? 1 : 2;
    if (remaining < 0) return false;
  }
  return true;
}

/// One page of a list RPC. [nextCursor] is only set when the daemon says the
/// list was truncated, so callers never page past the end. Cursor shape is
/// opaque to callers: newer daemons return a keyset map, older ones an int.
class ListPage<T> {
  const ListPage({
    required this.items,
    required this.truncated,
    this.nextCursor,
  });

  final List<T> items;
  final bool truncated;

  /// Forward verbatim as the next request's `cursor`; never synthesize one.
  final Object? nextCursor;
}

class CardWriteResult {
  const CardWriteResult({
    required this.id,
    required this.name,
    this.updated = false,
  });
  final String id;
  final String name;
  final bool updated;
}

class CardImportResult {
  const CardImportResult({
    required this.id,
    required this.name,
    this.renamed = false,
  });
  final String id;
  final String name;
  final bool renamed;
}

/// Metadata of `vault.archive.collect`: a base64 ZIP and the domains the daemon
/// actually included. Never contains provider credentials.
class VaultArchive {
  const VaultArchive({
    required this.archive,
    required this.bytes,
    required this.domains,
  });
  final String archive;
  final int bytes;
  final List<String> domains;
}

/// Metadata-only report from `vault.archive.inspect`. No entry contents are
/// decoded into this object.
class VaultArchiveInspection {
  const VaultArchiveInspection({
    required this.format,
    required this.version,
    this.createdAt,
    required this.includesSecrets,
    required this.domains,
    required this.sessionCount,
    required this.messageCount,
    required this.companionCount,
  });
  final String format;
  final int version;
  final int? createdAt;
  final bool includesSecrets;
  final List<Map<String, dynamic>> domains;
  final int sessionCount;
  final int messageCount;

  /// Count only: companion names are user data and are not shown by the UI.
  final int companionCount;
}

/// Counts returned by `vault.archive.apply`.
class VaultArchiveApplyResult {
  const VaultArchiveApplyResult({
    required this.sessionsInserted,
    required this.sessionsSkipped,
    required this.messagesInserted,
    required this.messagesSkipped,
    required this.summariesInserted,
    required this.journalEntriesInserted,
    required this.applied,
    required this.notApplied,
  });
  final int sessionsInserted;
  final int sessionsSkipped;
  final int messagesInserted;
  final int messagesSkipped;
  final int summariesInserted;
  final int journalEntriesInserted;
  final List<String> applied;
  final List<String> notApplied;
}

/// Counts returned by `sessions.media.scrub`.
class SessionMediaScrubResult {
  const SessionMediaScrubResult({
    required this.imagesFound,
    required this.bytesExtracted,
    required this.sessionsScanned,
    this.backupPath,
  });
  final int imagesFound;
  final int bytesExtracted;
  final int sessionsScanned;
  final String? backupPath;
}

/// Counts returned by `stmm.rebuild`.
class StmmRebuildResult {
  const StmmRebuildResult({
    required this.created,
    required this.updated,
    required this.skipped,
    required this.pruned,
  });
  final int created;
  final int updated;
  final int skipped;
  final int pruned;
}

/// One echo chip row from `echo.list`. [chipJson] is the daemon-stored
/// serialized chip payload, kept opaque at the wire boundary.
class EchoChipInfo {
  const EchoChipInfo({
    required this.id,
    required this.characterId,
    required this.chipJson,
  });
  final String id;
  final String characterId;
  final String chipJson;
}

/// Result of one `mcp.tools_call`: the daemon's flattened tool output plus the
/// typed content array, structured payload, and error flag.
class McpToolCallResult {
  const McpToolCallResult({
    required this.text,
    required this.content,
    this.structuredContent,
    this.isError = false,
  });
  final String text;
  final List<Map<String, dynamic>> content;
  final Object? structuredContent;
  final bool isError;
}
/// Descriptor returned by `display-model.resolve`: the daemon-owned curated
/// catalog entry for one display-model id (R-019). Local blobs stay
/// client-side; only this curated metadata crosses the wire. No credentials.
class DisplayModelDescriptor {
  const DisplayModelDescriptor({
    required this.id,
    required this.name,
    required this.format,
    required this.source,
    required this.file,
    required this.url,
  });
  final String id;
  final String name;
  final String format;
  final String source;
  final String file;
  final String url;
}

/// Sticker metadata returned by `stickers.list` / `stickers.put`. Bytes never
/// cross the wire in list replies; `stickers.get` carries them base64.
class StickerInfo {
  const StickerInfo({
    required this.id,
    required this.name,
    required this.size,
    required this.createdAt,
    required this.updatedAt,
  });
  final String id;
  final String name;
  final int size;
  final int createdAt;
  final int updatedAt;
}

/// Payload returned by `stickers.get`: base64 at the boundary only.
class StickerData {
  const StickerData({
    required this.id,
    required this.name,
    required this.dataB64,
  });
  final String id;
  final String name;
  final String dataB64;
}

/// Reply of `dating_sim.generate_narrative`: the next scene subtitle, the
/// choices offered for it, and the provider/model the daemon used.
class DatingNarrative {
  const DatingNarrative({
    required this.subtitle,
    required this.choices,
    required this.providerId,
    required this.model,
  });
  final String subtitle;
  final List<String> choices;
  final String providerId;
  final String model;
}

/// Token-free projection of the daemon-local Discord lifecycle
/// (`discord.status`).
class DiscordStatus {
  const DiscordStatus({required this.running, required this.hasToken});
  final bool running;
  final bool hasToken;
}

/// Reply of `gaming.ping`: whether the TCP probe connected, and its
/// round-trip latency in milliseconds (`null` when unreachable).
class GamingPingResult {
  const GamingPingResult({required this.reachable, this.latencyMs});
  final bool reachable;
  final int? latencyMs;
}

/// Reply of `acp.answer_permission`: whether the daemon accepted the
/// answer, the answered request id, and the decision echoed back.
class AcpAnswerPermissionResult {
  const AcpAnswerPermissionResult({
    required this.ok,
    required this.requestId,
    required this.decision,
  });

  final bool ok;
  final String requestId;
  final String decision;
}

/// Reply of `chat.send`: the effective session id and the assistant
/// message id for the turn (wire `ChatSendReply`, serde camelCase).
class ChatSendResult {
  const ChatSendResult({required this.sessionId, required this.messageId});

  final String sessionId;
  final String messageId;
}

/// Reply of `sessions.import`: lowercase status (`applied`/`duplicate`/
/// `older`/`conflict`) plus the stored revision.
class SessionImportResult {
  const SessionImportResult({required this.status, required this.revision});

  final String status;
  final int? revision;
}

/// Reply of `runtime.status` (wire `RuntimeStatusReply`, camelCase).
class RuntimeStatusResult {
  const RuntimeStatusResult({
    required this.app,
    required this.version,
    required this.pid,
    required this.uptimeSeconds,
    required this.protocol,
  });

  final String app;
  final String version;
  final int pid;
  final int uptimeSeconds;
  final String protocol;
}

/// Reply of `sessions.create`: the new session row (id, title, timestamps,
/// stored metadata object).
class SessionCreateResult {
  const SessionCreateResult({
    required this.sessionId,
    required this.title,
    required this.createdAt,
    required this.updatedAt,
    required this.metadata,
  });
  final String sessionId;
  final String title;
  final int createdAt;
  final int updatedAt;
  final Map<String, dynamic> metadata;
}

/// Reply of `llm.complete`: raw completion text, the parsed JSON value when
/// `responseFormat` was `json`, and the resolved provider/model echoes.
class LlmCompleteResult {
  const LlmCompleteResult({
    required this.text,
    this.json,
    this.finishReason,
    required this.providerId,
    required this.model,
  });
  final String text;
  final Object? json;
  final String? finishReason;
  final String providerId;
  final String model;
}

/// Reply of `vision.describe`: the image caption and the resolved
/// provider/model echoes.
class VisionDescribeResult {
  const VisionDescribeResult({
    required this.caption,
    this.finishReason,
    required this.providerId,
    required this.model,
  });
  final String caption;
  final String? finishReason;
  final String providerId;
  final String model;
}

enum DaemonConnectionState {
  disconnected,
  connecting,
  authenticating,
  connected,
  reconnecting,
  failed,
}

enum DaemonFailureKind {
  none,
  transport,
  auth,
  timeout,
  rpc,
  protocol,
  notConnected,
}

class DaemonClientException implements Exception {
  const DaemonClientException({
    required this.kind,
    required this.message,
    this.code,
  });

  final DaemonFailureKind kind;
  final String message;
  final String? code;

  @override
  String toString() => 'DaemonClientException(${kind.name}): $message';
}

/// Immutable view state published to the UI after every transition.
class DaemonStatus {
  const DaemonStatus({
    required this.state,
    this.core,
    this.error,
    this.host,
    this.attempt = 0,
  });

  final DaemonConnectionState state;
  final CoreStatus? core;
  final DaemonClientException? error;
  final String? host;
  final int attempt;

  bool get isConnected => state == DaemonConnectionState.connected;
}

/// Connects, authenticates, correlates RPC replies, probes `core.status`, and
/// reconnects with bounded backoff. Transports are injected so every behaviour
/// can be tested with an in-memory fake — no live daemon required.
class DaemonClient {
  /// Minimum timeout for `acp.run` / `acp.prompt`, whose daemon turns can
  /// wait on human permission approvals (gateway timeout: 320s).
  static const Duration _longTurnMinTimeout = Duration(seconds: 330);

  static bool _journalSearchEmbeddingAliasWarned = false;
  DaemonClient({
    DaemonTransportFactory? transportFactory,
    this.caAwareTransportFactory,
    this.reconnectPolicy = const ReconnectPolicy(),
    this.authTimeout = const Duration(seconds: 5),
    this.rpcTimeout = const Duration(seconds: 15),
    this.heartbeatInterval = const Duration(seconds: 30),
  }) {
    final injectedFactory = transportFactory;
    _transportFactory =
        injectedFactory ??
        (() => DirectWebSocketTransport(caCertPath: _caCertPath));
  }

  late final DaemonTransportFactory _transportFactory;
  final CaAwareDaemonTransportFactory? caAwareTransportFactory;
  String? _caCertPath;
  final ReconnectPolicy reconnectPolicy;
  final Duration authTimeout;
  final Duration rpcTimeout;

  /// How often an authenticated client pings the gateway. The daemon reaps a
  /// peer with no inbound frame for `DEAD_PEER_TTL` (75 s, ~2× the SDK's 30 s
  /// cadence), so this must stay well under that TTL.
  final Duration heartbeatInterval;

  DaemonTransport? _transport;
  StreamSubscription<String>? _messageSub;
  StreamSubscription<Object>? _errorSub;
  ConnectionSettings? _settings;
  Timer? _reconnectTimer;
  Timer? _heartbeatTimer;
  bool _wantsConnection = false;
  bool _authenticated = false;
  int _nextId = 0;
  int _attempt = 0;
  final Map<int, Completer<RpcReply>> _pending = <int, Completer<RpcReply>>{};
  Completer<void>? _authCompleter;
  final StreamController<DaemonStatus> _status =
      StreamController<DaemonStatus>.broadcast();

  DaemonStatus _snapshot = const DaemonStatus(
    state: DaemonConnectionState.disconnected,
  );

  DaemonStatus get snapshot => _snapshot;
  Stream<DaemonStatus> get statusStream => _status.stream;

  /// Typed event listeners. The client owns the `token.delta` subscription and
  /// re-establishes it after every authenticated socket, so a daemon reconnect
  /// does not leave the chat surface deaf. Multiple screens may listen at once;
  /// callers must invoke the returned handle in `dispose` so a disposed screen
  /// does not consume events (the old single slot was silently overwritten).
  final Set<void Function(GatewayEventFrame event)> _eventSubscribers =
      <void Function(GatewayEventFrame event)>{};

  /// Auto-subscribed built-in topics pinned by this client once authenticated.
  /// Pinned topics are never unsubscribed by screen-level [releaseTopics] calls
  /// so disposing a sibling screen (e.g. StageScreen) cannot kill a shared
  /// topic like `token.delta` that ChatScreen relies on.
  final Set<String> _pinnedTopics = <String>{};

  /// Per-topic reference counts held by mounted surfaces (`ChatScreen`,
  /// `StageRenderStateBinding`, etc.). Wire `event.subscribe` fires on 0 -> 1
  /// (unless already pinned) and `event.unsubscribe` fires only on 1 -> 0
  /// (unless pinned).
  final Map<String, int> _topicRefCounts = <String, int>{};

  /// Serializes wire `event.subscribe` / `event.unsubscribe` RPCs per client
  /// so a dispose followed immediately by a replacement mount cannot reorder
  /// onto the shared daemon socket.
  Future<void> _topicRpcChain = Future<void>.value();

  /// Registers [listener] and returns its unsubscribe handle.
  void Function() onEvent(void Function(GatewayEventFrame event) listener) {
    _eventSubscribers.add(listener);
    return () => _eventSubscribers.remove(listener);
  }

  /// Acquire a refcounted subscription to one daemon event [topic].
  Future<void> acquireTopic(String topic) => acquireTopics(<String>[topic]);

  /// Release a refcounted subscription to one daemon event [topic].
  Future<void> releaseTopic(String topic) => releaseTopics(<String>[topic]);

  /// Acquire refcounted subscriptions to [topics] in a single serialized RPC.
  Future<void> acquireTopics(Iterable<String> topics) {
    final toSubscribe = <String>[];
    final seen = <String>{};
    for (final topic in topics) {
      if (!seen.add(topic)) continue;
      final prev = _topicRefCounts[topic] ?? 0;
      _topicRefCounts[topic] = prev + 1;
      if (prev == 0) {
        toSubscribe.add(topic);
      }
    }
    if (toSubscribe.isEmpty) return _topicRpcChain;
    return _enqueueTopicRpc('event.subscribe', toSubscribe);
  }

  /// Release refcounted subscriptions to [topics] in a single serialized RPC.
  /// Pinned built-in topics and topics still held by another caller stay
  /// subscribed on the wire.
  Future<void> releaseTopics(Iterable<String> topics) {
    final toUnsubscribe = <String>[];
    final seen = <String>{};
    for (final topic in topics) {
      if (!seen.add(topic)) continue;
      final prev = _topicRefCounts[topic] ?? 0;
      if (prev <= 0) continue;
      final next = prev - 1;
      if (next == 0) {
        _topicRefCounts.remove(topic);
        if (!_pinnedTopics.contains(topic)) {
          toUnsubscribe.add(topic);
        }
      } else {
        _topicRefCounts[topic] = next;
      }
    }
    if (toUnsubscribe.isEmpty) return _topicRpcChain;
    return _enqueueTopicRpc('event.unsubscribe', toUnsubscribe);
  }

  /// Re-send `event.subscribe` for already-acquired [topics] after a reconnect
  /// without changing reference counts.
  Future<void> resubscribeTopics(Iterable<String> topics) {
    final list = <String>[];
    final seen = <String>{};
    for (final topic in topics) {
      if (!seen.add(topic)) continue;
      if (!_pinnedTopics.contains(topic)) {
        list.add(topic);
      }
    }
    if (list.isEmpty) return _topicRpcChain;
    return _enqueueTopicRpc('event.subscribe', list);
  }

  Future<void> _enqueueTopicRpc(String action, List<String> topics) {
    return _topicRpcChain = _topicRpcChain.then<void>((_) async {
      try {
        await call(action, payload: <String, dynamic>{'topics': topics});
      } on Object {
        // Subscription failure is non-fatal: surfaces degrade quietly.
      }
    });
  }

  final Set<void Function(PresenceChangedData)> _presenceListeners =
      <void Function(PresenceChangedData)>{};
  final Set<void Function(StatusChangedData)> _statusListeners =
      <void Function(StatusChangedData)>{};
  final Set<void Function(AcpEventData)> _acpPermissionListeners =
      <void Function(AcpEventData)>{};
  final Set<void Function(AcpEventData)> _acpUpdateListeners =
      <void Function(AcpEventData)>{};

  /// Registers a listener for decoded `presence.changed` frames. Malformed
  /// payloads are skipped: listeners only ever see real daemon data.
  void Function() onPresenceChanged(
    void Function(PresenceChangedData data) listener,
  ) {
    _presenceListeners.add(listener);
    return () => _presenceListeners.remove(listener);
  }

  /// Registers a listener for decoded `status.changed` frames. Malformed
  /// payloads are skipped: listeners only ever see real daemon data.
  void Function() onStatusChanged(
    void Function(StatusChangedData data) listener,
  ) {
    _statusListeners.add(listener);
    return () => _statusListeners.remove(listener);
  }

  /// Registers a listener for decoded `acp.event` permission requests.
  /// Update-kind events and malformed payloads are skipped: listeners only
  /// ever see real daemon permission requests.
  void Function() onAcpPermission(
    void Function(AcpEventData data) listener,
  ) {
    _acpPermissionListeners.add(listener);
    return () => _acpPermissionListeners.remove(listener);
  }

  /// Registers a listener for decoded `acp.event` streamed updates.
  /// Permission-kind events and malformed payloads are skipped: listeners only
  /// ever see real daemon update frames.
  void Function() onAcpUpdate(
    void Function(AcpEventData data) listener,
  ) {
    _acpUpdateListeners.add(listener);
    return () => _acpUpdateListeners.remove(listener);
  }

  void _emit({
    DaemonConnectionState? state,
    CoreStatus? core,
    DaemonClientException? error,
    int? attempt,
    bool clearCore = false,
    bool clearError = false,
  }) {
    _snapshot = DaemonStatus(
      state: state ?? _snapshot.state,
      core: clearCore ? null : core ?? _snapshot.core,
      error: clearError ? null : error ?? _snapshot.error,
      // Settings are cleared on disconnect, so the host clears with them.
      host: _settings?.host,
      attempt: attempt ?? _snapshot.attempt,
    );
    if (!_status.isClosed) _status.add(_snapshot);
  }

  /// Validate then open a connection. The first frame sent is always auth.
  Future<void> connect(ConnectionSettings settings) async {
    final errors = settings.validationErrors();
    if (errors.isNotEmpty) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: errors.first,
      );
    }
    _wantsConnection = true;
    _settings = settings;
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
    _attempt = 0;
    await _open();
  }

  /// Instance variant: parse [uri] into [ConnectionSettings] and delegate to
  /// [connect]. Named to avoid the Dart static/instance name collision on
  /// `connect`.
  Future<void> connectUri(String uri, String token) async {
    await connect(_settingsFromUri(uri, token));
  }

  /// Static convenience factory: connect to [uri] with [token] and return an
  /// authenticated client. Dart forbids a static `connect` sharing a name
  /// with the instance `connect(ConnectionSettings)`, so this is named
  /// `fromUri`.
  static Future<DaemonClient> fromUri(String uri, String token) async {
    final client = DaemonClient();
    await client.connectUri(uri, token);
    return client;
  }

  static ConnectionSettings _settingsFromUri(String uri, String token) {
    final parsed = Uri.parse(uri);
    final scheme = parsed.scheme.isEmpty
        ? ConnectionSettings.defaultScheme
        : parsed.scheme;
    final host = parsed.host.isEmpty
        ? ConnectionSettings.defaultHost
        : parsed.host;
    final port = parsed.hasPort ? parsed.port : ConnectionSettings.defaultPort;
    final path = parsed.path.isEmpty
        ? ConnectionSettings.defaultPath
        : parsed.path;
    return ConnectionSettings(
      host: host,
      port: port,
      scheme: scheme,
      path: path,
      authToken: token,
    );
  }

  Future<void> _open() async {
    final settings = _settings;
    if (settings == null || !_wantsConnection) return;

    _authenticated = false;
    _emit(
      state: DaemonConnectionState.connecting,
      clearCore: true,
      clearError: true,
      attempt: 0,
    );
    _caCertPath = settings.caCertPath;
    await _teardownTransport();

    final transport = caAwareTransportFactory != null
        ? caAwareTransportFactory!(caCertPath: _caCertPath)
        : _transportFactory();
    _transport = transport;
    _messageSub = transport.messages.listen(
      _onMessage,
      onError: _onTransportSignal,
      onDone: () => _onTransportSignal(const TransportClosed()),
    );
    _errorSub = transport.errors.listen(_onTransportSignal);

    try {
      await transport.connect(settings.uri);
    } catch (e) {
      _onTransportSignal(
        DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'Could not open WebSocket: $e',
        ),
      );
      return;
    }

    // First message MUST be auth; the gateway closes with 1008 otherwise.
    _emit(state: DaemonConnectionState.authenticating);
    final auth = Completer<void>();
    _authCompleter = auth;
    transport.send(encodeAuthFrame(settings.authToken));

    try {
      await auth.future.timeout(
        authTimeout,
        onTimeout: () => throw DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message: 'Authentication timed out after ${authTimeout.inSeconds}s.',
        ),
      );
    } catch (e) {
      _authCompleter = null;
      if (!_wantsConnection) return;
      final failure = e is DaemonClientException
          ? e
          : DaemonClientException(
              kind: DaemonFailureKind.protocol,
              message: 'Authentication failed: $e',
            );
      _emit(state: DaemonConnectionState.failed, error: failure);
      // Auth/config failures are terminal: retrying a bad token is just noise.
      return;
    }

    if (!_wantsConnection) return;
    _authCompleter = null;
    _authenticated = true;
    // Auth accepted: the reconnect budget resets so transient outages
    // separated by healthy sessions never accumulate toward `failed`.
    // Consecutive failures (no successful auth in between) still grow
    // monotonically in _scheduleReconnect.
    _attempt = 0;
    _emit(state: DaemonConnectionState.connected, clearError: true, attempt: 0);
    _startHeartbeat();

    // Best-effort health probe: a degraded core is surfaced as an error on an
    // otherwise connected snapshot, never as a dropped connection.
    try {
      final core = await probeCoreStatus();
      if (_wantsConnection) _emit(core: core);
    } on DaemonClientException catch (e) {
      if (_wantsConnection) _emit(error: e);
    }

    // Subscriptions are per-socket: a reconnect lands on a fresh peer with no
    // topics, so re-opt in to every topic this client consumes.
    _subscribeEvents();
  }

  /// Best-effort re-subscription after auth (initial connect or reconnect).
  /// Each topic gets its own request: a daemon that rejects an unknown topic
  /// must not silence the topics it does support. Failures surface on the
  /// status stream as non-fatal errors; chat itself remains usable.
  void _subscribeEvents() {
    final builtIn = <String>[
      EventTopic.tokenDelta.wireName,
      EventTopic.settingsChanged.wireName,
      EventTopic.presenceChanged.wireName,
      EventTopic.statusChanged.wireName,
      EventTopic.acpEvent.wireName,
    ];
    _pinnedTopics.addAll(builtIn);
    for (final topic in builtIn) {
      unawaited(_subscribeTopic(topic));
    }
    final extra = _topicRefCounts.entries
        .where((e) => e.value > 0 && !_pinnedTopics.contains(e.key))
        .map((e) => e.key)
        .toList(growable: false);
    if (extra.isNotEmpty) {
      unawaited(_enqueueTopicRpc('event.subscribe', extra));
    }
  }

  Future<void> _subscribeTopic(String topic) async {
    try {
      final reply = await call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>[topic],
        },
      );
      if (!reply.ok && _wantsConnection) {
        _emit(
          error: DaemonClientException(
            kind: DaemonFailureKind.rpc,
            message: reply.error?.message ?? 'event.subscribe failed.',
            code: reply.error?.code,
          ),
        );
      }
    } on DaemonClientException catch (e) {
      if (_wantsConnection) _emit(error: e);
    }
  }

  /// Pings the gateway on [heartbeatInterval] while authenticated. The daemon
  /// closes a peer that sends nothing for `DEAD_PEER_TTL` (75 s), so an idle
  /// client would otherwise be reaped mid-session.
  void _startHeartbeat() {
    _heartbeatTimer?.cancel();
    _heartbeatTimer = Timer.periodic(heartbeatInterval, (_) {
      final transport = _transport;
      if (!_authenticated || !_wantsConnection || transport == null) return;
      try {
        transport.send(encodePingFrame());
      } on Object {
        // A send failure surfaces through the transport's error/done stream,
        // which drives the reconnect path; nothing to do here.
      }
    });
  }

  void _stopHeartbeat() {
    _heartbeatTimer?.cancel();
    _heartbeatTimer = null;
  }

  // Snapshot before dispatch because callbacks may unsubscribe themselves.
  // A bad payload cast in one view must not silence the other views.
  static void _dispatchEvent<T>(Set<void Function(T)> listeners, T event) {
    if (listeners.isEmpty) return;
    for (final listener in listeners.toList(growable: false)) {
      try {
        listener(event);
      } on Object catch (error, stack) {
        developer.log(
          'Event listener failed (${error.runtimeType})',
          name: 'DaemonClient',
          stackTrace: stack,
        );
      }
    }
  }

  void _onMessage(String text) {
    final frame = ServerFrame.parse(text);
    switch (frame.kind) {
      case ServerFrameKind.authOk:
      case ServerFrameKind.authenticated:
        if (!_authenticated) _completeAuth();
        break;
      case ServerFrameKind.rpc:
        final reply = frame.reply;
        if (reply != null) _deliver(reply);
        break;
      case ServerFrameKind.error:
        final raw = frame.error;
        final failure = DaemonClientException(
          kind: DaemonFailureKind.rpc,
          message: raw?.message ?? 'Gateway reported an error.',
          code: raw?.code,
        );
        if (!_authenticated) {
          _failAuth(failure);
        } else {
          _emit(error: failure);
        }
        _failAllPending(failure);
        break;
      case ServerFrameKind.event:
        // Topic is typed (EventTopic) and unknown topics decode to `unknown`
        // rather than throwing. Callers subscribe through `event.subscribe`
        // (chat_screen.dart) and consume payloads via onEvent listeners.
        final event = frame.event;
        if (event != null) {
          _dispatchEvent(_eventSubscribers, event);
          final payload = parseEventPayload(event);
          if (payload is PresenceChangedData) {
            _dispatchEvent(_presenceListeners, payload);
          } else if (payload is StatusChangedData) {
            _dispatchEvent(_statusListeners, payload);
          } else if (payload is AcpEventData) {
            if (payload.kind == 'permission') {
              _dispatchEvent(_acpPermissionListeners, payload);
            } else if (payload.kind == 'update') {
              _dispatchEvent(_acpUpdateListeners, payload);
            }
          }
        }
        break;
      case ServerFrameKind.pong:
      case ServerFrameKind.heartbeat:
      case ServerFrameKind.unknown:
        break;
    }
  }

  void _completeAuth() {
    final pendingAuth = _authCompleter;
    _authCompleter = null;
    if (pendingAuth != null && !pendingAuth.isCompleted) pendingAuth.complete();
  }

  void _failAuth(Object error) {
    final pendingAuth = _authCompleter;
    _authCompleter = null;
    if (pendingAuth != null && !pendingAuth.isCompleted) {
      pendingAuth.completeError(error);
    }
  }

  void _deliver(RpcReply reply) {
    final id = reply.id;
    if (id is! int) return;
    final completer = _pending.remove(id);
    if (completer != null && !completer.isCompleted) completer.complete(reply);
  }

  void _failAllPending(Object error) {
    for (final completer in _pending.values) {
      if (!completer.isCompleted) completer.completeError(error);
    }
    _pending.clear();
  }

  void _onTransportSignal(Object signal) {
    final failure = signal is DaemonClientException
        ? signal
        : DaemonClientException(
            kind: DaemonFailureKind.transport,
            message: signal is TransportClosed
                ? 'Gateway connection closed.'
                : 'Transport error: $signal',
          );

    if (!_authenticated) {
      _failAuth(failure);
      if (!_wantsConnection) return;
      // A transport failure before auth is still a transient socket problem:
      // retry under the same bounded policy used after auth. A genuine auth
      // rejection arrives as an error frame, not here, and stays terminal.
      if (failure.kind == DaemonFailureKind.transport) {
        _emit(state: DaemonConnectionState.reconnecting, error: failure);
        _scheduleReconnect();
        return;
      }
      _emit(state: DaemonConnectionState.failed, error: failure);
      return;
    }

    _failAllPending(failure);
    _authenticated = false;
    if (!_wantsConnection) {
      _emit(state: DaemonConnectionState.disconnected, clearError: true);
      return;
    }
    _emit(state: DaemonConnectionState.reconnecting, error: failure);
    _scheduleReconnect();
  }

  void _scheduleReconnect() {
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
    if (!_wantsConnection) return;
    final next = _attempt + 1;
    if (!reconnectPolicy.shouldAttempt(next)) {
      _emit(state: DaemonConnectionState.failed, attempt: _attempt);
      return;
    }
    _attempt = next;
    final delay = reconnectPolicy.delayForAttempt(next);
    _emit(state: DaemonConnectionState.reconnecting, attempt: next);
    _reconnectTimer = Timer(delay, () {
      _reconnectTimer = null;
      if (_wantsConnection) unawaited(_open());
    });
  }

  /// Typed RPC with id correlation and a per-call timeout.
  Future<RpcReply> call(String action, {Map<String, dynamic>? payload}) async {
    final transport = _transport;
    if (transport == null ||
        !_authenticated ||
        _snapshot.state != DaemonConnectionState.connected) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'Not connected to the daemon.',
      );
    }
    final id = ++_nextId;
    final completer = Completer<RpcReply>();
    _pending[id] = completer;
    try {
      try {
        final frame = RpcRequest(action: action, payload: payload, id: id).toWire();
        if (action == 'stt.transcribe' && !_transcriptionFrameFits(frame)) {
          throw _oversizeTranscription;
        }
        transport.send(frame);
      } on DaemonClientException {
        rethrow;
      } catch (e) {
        throw DaemonClientException(
          kind: DaemonFailureKind.transport,
          message: 'Could not send RPC "$action": $e',
        );
      }
      final effectiveTimeout =
          (action == 'acp.run' || action == 'acp.prompt') &&
              rpcTimeout < _longTurnMinTimeout
          ? _longTurnMinTimeout
          : rpcTimeout;
      return await completer.future.timeout(
        effectiveTimeout,
        onTimeout: () => throw DaemonClientException(
          kind: DaemonFailureKind.timeout,
          message:
              'RPC "$action" timed out after ${effectiveTimeout.inSeconds}s.',
        ),
      );
    } finally {
      _pending.remove(id);
    }
  }

  /// Read-only health probe. Never writes daemon state.
  Future<CoreStatus> probeCoreStatus() async {
    final reply = await call('core.status');
    if (!reply.ok) {
      final error = reply.error;
      throw DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: error?.message ?? 'core.status failed.',
        code: error?.code,
      );
    }
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'core.status reply did not contain an object payload.',
      );
    }
    return CoreStatus.fromJson(data);
  }

  // --- Typed wrappers for the daemon's action verbs -------------------------
  // Each maps 1:1 to a handler registered in crates/anima-daemon/src/gateway.rs.
  // A failed rpc reply is promoted to a DaemonClientException so callers do not
  // have to repeat error handling.

  /// Public [`_callOk`] seam for sibling extensions (e.g. the providers
  /// engine wrappers), replacing their duplicated ok-promotion helpers.
  Future<RpcReply> callOk(
    String action, {
    Map<String, dynamic>? payload,
  }) => _callOk(action, payload: payload);

  /// `runtime.status`: sanitized runtime metadata (wire `RuntimeStatusReply`).
  Future<RuntimeStatusResult> runtimeStatus() async {
    final reply = await _callOk('runtime.status');
    final pid = _field(reply, 'pid');
    final uptime = _field(reply, 'uptimeSeconds');
    return RuntimeStatusResult(
      app: _requiredString(reply, 'app'),
      version: _requiredString(reply, 'version'),
      pid: pid is num ? pid.toInt() : 0,
      uptimeSeconds: uptime is num ? uptime.toInt() : 0,
      protocol: _field(reply, 'protocol')?.toString() ?? '',
    );
  }

  /// Send one chat turn (`chat.send`, wire `ChatSendRequest` camelCase).
  ///
  /// Keys stay byte-identical to the historical raw payload
  /// (`sessionId`/`content`/`genUi`/`persona`/`attachments`); null
  /// optionals are omitted so legacy sends are unchanged. A failed reply
  /// is promoted to [DaemonClientException] by [_callOk]; a reply without
  /// string `sessionId`/`messageId` is a protocol error, matching the
  /// composer's old malformed-reply rejection.
  Future<ChatSendResult> chatSend({
    required String sessionId,
    required String content,
    bool genUi = true,
    Map<String, dynamic>? persona,
    List<Map<String, dynamic>>? attachments,
    bool? toolsEnabled,
    String? sceneHint,
  }) async {
    final trimmedSceneHint = sceneHint?.trim();
    final reply = await _callOk(
      'chat.send',
      payload: <String, dynamic>{
        'sessionId': sessionId,
        'content': content,
        'genUi': genUi,
        if (persona != null) 'persona': persona,
        if (attachments != null && attachments.isNotEmpty)
          'attachments': attachments,
        if (toolsEnabled != null) 'toolsEnabled': toolsEnabled,
        if (trimmedSceneHint != null && trimmedSceneHint.isNotEmpty)
          'sceneHint': trimmedSceneHint,
      },
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Malformed chat.send reply.',
      );
    }
    final sid = data['sessionId'];
    final mid = data['messageId'];
    if (sid is! String || mid is! String) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Malformed chat.send reply.',
      );
    }
    return ChatSendResult(sessionId: sid, messageId: mid);
  }

  Future<RpcReply> _callOk(
    String action, {
    Map<String, dynamic>? payload,
  }) async {
    final reply = await call(action, payload: payload);
    if (!reply.ok) {
      throw DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: reply.error?.message ?? '$action failed.',
        code: reply.error?.code,
      );
    }
    return reply;
  }

  static List<Map<String, dynamic>> _objects(RpcReply reply, String key) {
    final data = reply.data;
    if (data is! Map<String, dynamic>) return const <Map<String, dynamic>>[];
    final raw = data[key];
    if (raw is! List) return const <Map<String, dynamic>>[];
    return raw.whereType<Map<String, dynamic>>().toList(growable: false);
  }

  static Object? _field(RpcReply reply, String key) {
    final data = reply.data;
    if (data is! Map<String, dynamic>) return null;
    return data[key];
  }

  /// The next request cursor for a keyset list RPC: use the daemon's value
  /// as-is when present, and synthesize an offset only for older daemons.
  static Object? _listPageCursor(
    RpcReply reply,
    int pageSize,
    Object? current,
    bool truncated,
  ) {
    if (!truncated) return null;
    final wire = _field(reply, 'cursor');
    if (wire is Map<String, dynamic> || wire is int) return wire;
    final previous = current is int ? current : 0;
    return previous + pageSize;
  }

  static String _requiredString(RpcReply reply, String key) {
    final v = _field(reply, key);
    if (v is! String) {
      final action = reply.action.isEmpty ? key : reply.action;
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid $key in $action reply.',
      );
    }
    return v;
  }

  static int _requiredInt(RpcReply reply, String key) {
    final v = _field(reply, key);
    if (v is int || (v is num && v.isFinite && v.truncate() == v)) {
      return (v as num).toInt();
    }
    throw DaemonClientException(
      kind: DaemonFailureKind.protocol,
      message: 'Invalid $key in ${reply.action} reply.',
    );
  }

  static bool _requiredBool(RpcReply reply, String key, {String? message}) {
    final v = _field(reply, key);
    if (v is! bool) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: message ?? 'Invalid $key in ${reply.action} reply.',
      );
    }
    return v;
  }

  static List<String> _strings(RpcReply reply, String key) {
    final raw = _field(reply, key);
    if (raw is! List || raw.any((item) => item is! String)) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid $key in ${reply.action} reply.',
      );
    }
    return raw.cast<String>().toList(growable: false);
  }

  static List<Map<String, dynamic>> _requiredObjects(
    RpcReply reply,
    String key,
  ) {
    final raw = _field(reply, key);
    if (raw is! List || raw.any((item) => item is! Map<String, dynamic>)) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid $key in ${reply.action} reply.',
      );
    }
    return raw.cast<Map<String, dynamic>>().toList(growable: false);
  }

  /// Stop an in-flight chat turn (`chat.cancel`).
  Future<bool> cancelChat(String sessionId) async {
    final reply = await _callOk(
      'chat.cancel',
      payload: <String, dynamic>{'session_id': sessionId},
    );
    final data = reply.data;
    return data is Map<String, dynamic> && data['cancelled'] == true;
  }

  /// Prior persisted turns of a session (`chat.history`), newest page first.
  ///
  /// The daemon's keyset cursor `{createdAt, rowId}` is forwarded verbatim so
  /// rows sharing a timestamp are not skipped or repeated. Older daemons that
  /// omit the cursor fall back to the oldest `createdAt`.
  /// Pages are returned oldest-first for display, but each new page contains
  /// turns strictly older than the cursor.
  Future<ListPage<Map<String, dynamic>>> chatHistoryPage(
    String sessionId, {
    int limit = 50,
    Object? cursor,
  }) async {
    final payload = <String, dynamic>{
      'session_id': sessionId,
      'limit': limit,
      if (cursor != null) 'cursor': cursor,
    };
    final reply = await _callOk('chat.history', payload: payload);
    final data = reply.data;
    // Older daemons reply with a bare array; treat it as a complete page.
    if (data is List) {
      return ListPage(
        items: data.whereType<Map<String, dynamic>>().toList(growable: false),
        truncated: false,
      );
    }
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid chat.history reply.',
      );
    }
    final messages = data['messages'];
    if (messages is! List) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid messages in chat.history reply.',
      );
    }
    final items = messages.whereType<Map<String, dynamic>>().toList();
    final truncated = data['truncated'] == true;
    // Prefer the daemon's composite cursor; a bare createdAt is the legacy
    // fallback for daemons that do not send one.
    final wireCursor = data['cursor'];
    final fallback = items.isEmpty ? null : items.first['createdAt'];
    final candidate = truncated ? (wireCursor ?? fallback) : null;
    final nextCursor = candidate is Map<String, dynamic> || candidate is int
        ? candidate
        : null;
    return ListPage(
      items: items.toList(growable: false),
      truncated: nextCursor != null,
      nextCursor: nextCursor,
    );
  }

  /// Bare-list view of [chatHistoryPage] for callers that only need the first
  /// page (and for older daemons that reply with an array).
  Future<List<Map<String, dynamic>>> chatHistory(String sessionId) async =>
      (await chatHistoryPage(sessionId)).items;

  /// Read a typed settings section (`settings.get`). The daemon carries the
  /// section as a JSON string; decode it into a map for callers.
  Future<Map<String, dynamic>> settingsGet(String section) async {
    final reply = await _callOk(
      'settings.get',
      payload: <String, dynamic>{'section': section},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) return const <String, dynamic>{};
    final raw = data['settings'];
    if (raw is String) {
      try {
        final decoded = jsonDecode(raw);
        if (decoded is Map<String, dynamic>) return decoded;
      } on FormatException {
        return const <String, dynamic>{};
      }
    }
    if (raw is Map<String, dynamic>) return raw;
    return const <String, dynamic>{};
  }

  /// Write a whole typed settings section (`settings.set`). Returns the
  /// daemon's `ok` flag; a failed write is promoted to an exception by _callOk.
  Future<bool> settingsSet(
    String section,
    Map<String, dynamic> settings,
  ) async {
    final reply = await _callOk(
      'settings.set',
      payload: <String, dynamic>{'section': section, 'settings': settings},
    );
    final data = reply.data;
    return data is Map<String, dynamic> && data['ok'] == true;
  }

  /// Apply one control-strip action's daemon-owned effect
  /// (`control_strip.dispatch`). `visible`, when null, toggles the persisted
  /// value daemon-side; otherwise it sets it explicitly. Returns the
  /// persisted visibility now in effect; an unknown action or a disabled
  /// gateway surfaces as a [DaemonClientException] from `_callOk`.
  Future<bool> controlStripDispatch(String action, {bool? visible}) async {
    final reply = await _callOk(
      'control_strip.dispatch',
      payload: <String, dynamic>{
        'action': action,
        if (visible != null) 'visible': visible,
      },
    );
    final data = reply.data;
    if (data is! Map<String, dynamic> || data['visible'] is! bool) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'control_strip.dispatch returned invalid shape',
      );
    }
    return data['visible'] as bool;
  }

  /// Probe one TCP endpoint (`gaming.ping`). Returns whether the connect
  /// succeeded and its round-trip latency in ms (`null` when unreachable).
  Future<GamingPingResult> gamingPing(String host, int port) async {
    final reply = await _callOk(
      'gaming.ping',
      payload: <String, dynamic>{'host': host, 'port': port},
    );
    final latency = _field(reply, 'latencyMs');
    int? latencyMs;
    if (latency is num) {
      latencyMs = latency.toInt();
    } else if (latency != null) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid latencyMs in gaming.ping reply.',
      );
    }
    return GamingPingResult(
      reachable: _requiredBool(reply, 'reachable'),
      latencyMs: latencyMs,
    );
  }

  /// List models for a provider (`providers.models`).
  Future<(String providerId, List<Map<String, dynamic>> models)>
  providersModels(String providerId) async {
    final reply = await _callOk(
      'providers.models',
      payload: <String, dynamic>{'providerId': providerId},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'providers.models returned invalid shape',
      );
    }
    final id = data['providerId'] as String?;
    final models = data['models'];
    if (id == null || id.isEmpty || models is! List) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'providers.models returned invalid shape',
      );
    }
    return (id, models.whereType<Map<String, dynamic>>().toList());
  }

  /// List provider metadata (`providers.list`). The daemon never puts
  /// credentials on the wire, so each row is allowlisted metadata only.
  Future<List<Map<String, dynamic>>> providersList() async {
    final reply = await _callOk('providers.list');
    return _objects(reply, 'providers');
  }

  /// Create or update a provider (`providers.save`). Returns the daemon's
  /// canonical provider id. The payload is forwarded unchanged so callers keep
  /// full control over credential rotation (`apiKey` / `rotateSecrets`).
  Future<String> providersSave(Map<String, dynamic> payload) async {
    final reply = await _callOk('providers.save', payload: payload);
    return _requiredString(reply, 'id');
  }

  /// Delete a provider (`providers.delete`). A missing row returns false.
  /// A reviewed deletion pins the exact instance (`*` for the default) and
  /// the revision the user saw, never the primary at the time of deletion.
  Future<bool> providersDelete(
    String id, {
    String? instanceId,
    int? expectedUpdatedAt,
  }) async {
    if (expectedUpdatedAt != null &&
        (expectedUpdatedAt <= 0 || instanceId == null || instanceId.isEmpty ||
            id.contains(':') || !isProviderSelector('$id:$instanceId'))) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Review the provider account again before deleting it.',
      );
    }
    // An older host ignores unknown guard fields. Omit every legacy ID
    // from a reviewed delete so it must refuse rather than delete blindly.
    final reply = await _callOk(
      'providers.delete',
      payload: expectedUpdatedAt == null
          ? <String, dynamic>{'id': id, if (instanceId != null) 'instanceId': instanceId}
          : <String, dynamic>{
              'expectedProviderId': '$id:$instanceId',
              'expectedUpdatedAt': expectedUpdatedAt,
            },
    );
    return _requiredBool(
      reply,
      'deleted',
      message: 'Invalid providers.delete reply.',
    );
  }

  /// Resolve a display-model descriptor by id (`display-model.resolve`).
  /// The daemon owns the curated settings catalog (R-019); this wrapper only
  /// returns its descriptor. A failed reply is promoted to an exception by
  /// _callOk, so an unknown id never yields a fabricated descriptor.
  Future<DisplayModelDescriptor> displayModelResolve(String id) async {
    final reply = await _callOk(
      'display-model.resolve',
      payload: <String, dynamic>{'id': id},
    );
    return DisplayModelDescriptor(
      id: _requiredString(reply, 'id'),
      name: _requiredString(reply, 'name'),
      format: _requiredString(reply, 'format'),
      source: _requiredString(reply, 'source'),
      file: _requiredString(reply, 'file'),
      url: _requiredString(reply, 'url'),
    );
  }


  /// List the daemon display-model catalog (`display-model.list`).
  /// Merge precedence (R-019) is applied by callers: the daemon catalog wins
  /// on id conflict, client presets fill gaps. Malformed rows are skipped;
  /// a reply without a `models` array fails closed with a protocol error.
  Future<List<DisplayModelDescriptor>> displayModelList() async {
    final reply = await _callOk('display-model.list');
    final raw = _requiredObjects(reply, 'models');
    final out = <DisplayModelDescriptor>[];
    for (final row in raw) {
      final id = row['id'];
      final name = row['name'];
      final format = row['format'];
      final source = row['source'];
      final file = row['file'];
      final url = row['url'];
      if (id is! String ||
          id.isEmpty ||
          name is! String ||
          format is! String ||
          source is! String ||
          file is! String ||
          url is! String) {
        continue;
      }
      out.add(
        DisplayModelDescriptor(
          id: id,
          name: name,
          format: format,
          source: source,
          file: file,
          url: url,
        ),
      );
    }
    return out;
  }

  /// List stickers newest-first (`stickers.list`). Metadata only.
  /// Malformed rows are skipped rather than failing the whole list.
  Future<List<StickerInfo>> stickersList() async {
    final reply = await _callOk('stickers.list');
    final raw = _objects(reply, 'stickers');
    final out = <StickerInfo>[];
    for (final row in raw) {
      final info = _stickerInfoRow(row);
      if (info != null) out.add(info);
    }
    return out;
  }

  /// Create or replace a sticker (`stickers.put`). [dataB64] is standard
  /// base64 at the boundary only; the daemon owns the stored bytes.
  Future<StickerInfo> stickersPut({
    required String id,
    required String name,
    required String dataB64,
  }) async {
    final reply = await _callOk(
      'stickers.put',
      payload: <String, dynamic>{'id': id, 'name': name, 'dataB64': dataB64},
    );
    final raw = _field(reply, 'sticker');
    final info = raw is Map<String, dynamic> ? _stickerInfoRow(raw) : null;
    if (info == null) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid stickers.put reply.',
      );
    }
    return info;
  }

  /// Fetch one sticker payload (`stickers.get`).
  Future<StickerData> stickersGet(String id) async {
    final reply = await _callOk(
      'stickers.get',
      payload: <String, dynamic>{'id': id},
    );
    return StickerData(
      id: _requiredString(reply, 'id'),
      name: _requiredString(reply, 'name'),
      dataB64: _requiredString(reply, 'dataB64'),
    );
  }

  /// Delete one sticker (`stickers.delete`). Returns whether a row was
  /// removed; a missing id is `false`, not an error.
  Future<bool> stickersDelete(String id) async {
    final reply = await _callOk(
      'stickers.delete',
      payload: <String, dynamic>{'id': id},
    );
    return _requiredBool(reply, 'deleted');
  }

  static StickerInfo? _stickerInfoRow(Map<String, dynamic> row) {
    final id = row['id'];
    final name = row['name'];
    final size = row['size'];
    final createdAt = row['createdAt'];
    final updatedAt = row['updatedAt'];
    if (id is! String || id.isEmpty || name is! String) return null;
    if (size is! num || !size.isFinite) return null;
    if (createdAt is! num || !createdAt.isFinite) return null;
    if (updatedAt is! num || !updatedAt.isFinite) return null;
    return StickerInfo(
      id: id,
      name: name,
      size: size.toInt(),
      createdAt: createdAt.toInt(),
      updatedAt: updatedAt.toInt(),
    );
  }


  /// Read dating-sim state (`dating_sim.get`).
  Future<String> datingSimGet(String characterId) async {
    final reply = await _callOk(
      'dating_sim.get',
      payload: <String, dynamic>{'character_id': characterId},
    );
    return _requiredString(reply, 'state_json');
  }

  /// Write dating-sim state (`dating_sim.set`).
  Future<bool> datingSimSet(String characterId, String stateJson) async {
    final reply = await _callOk(
      'dating_sim.set',
      payload: <String, dynamic>{
        'character_id': characterId,
        'state_json': stateJson,
      },
    );
    return _requiredBool(
      reply,
      'ok',
      message: 'Invalid dating_sim.set reply.',
    );
  }

  /// Evaluate dating-sim input (`dating_sim.evaluate`).
  Future<Map<String, dynamic>> datingSimEvaluate(dynamic input) async {
    final payload = input is Map<String, dynamic>
        ? input
        : <String, dynamic>{'input': input};
    final reply = await _callOk('dating_sim.evaluate', payload: payload);
    final data = reply.data;
    return data is Map<String, dynamic> ? data : const <String, dynamic>{};
  }

  /// Generate the next dating-sim narrative (`dating_sim.generate_narrative`).
  /// [context] is required by the daemon (bounded to 8 KiB there); null
  /// optionals are omitted rather than sent as null.
  Future<DatingNarrative> datingSimGenerateNarrative({
    String? characterId,
    String? universeId,
    required String context,
    double? mood,
    double? intimacy,
  }) async {
    final payload = <String, dynamic>{'context': context};
    if (characterId != null && characterId.isNotEmpty) {
      payload['characterId'] = characterId;
    }
    if (universeId != null && universeId.isNotEmpty) {
      payload['universeId'] = universeId;
    }
    if (mood != null && mood.isFinite) payload['mood'] = mood;
    if (intimacy != null && intimacy.isFinite) payload['intimacy'] = intimacy;
    final reply = await _callOk(
      'dating_sim.generate_narrative',
      payload: payload,
    );
    final choices = _strings(reply, 'choices');
    if (choices.isEmpty || choices.length > 4) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid choices in dating_sim.generate_narrative reply.',
      );
    }
    return DatingNarrative(
      subtitle: _requiredString(reply, 'subtitle'),
      choices: choices,
      providerId: _requiredString(reply, 'providerId'),
      model: _requiredString(reply, 'model'),
    );
  }

  /// Recent short-term-memory summaries (`stmm.list`).
  Future<List<Map<String, dynamic>>> stmmList({
    int limit = 50,
    String? characterId,
    String? universeId,
  }) async {
    final charScope = characterId?.trim();
    final univScope = universeId?.trim();
    final reply = await _callOk(
      'stmm.list',
      payload: <String, dynamic>{
        'limit': limit,
        if (charScope != null && charScope.isNotEmpty)
          'character_id': charScope,
        if (univScope != null && univScope.isNotEmpty)
          'universe_id': univScope,
      },
    );
    return _objects(reply, 'summaries');
  }

  /// Delete one short-term summary (`stmm.delete`). Returns whether a row was
  /// removed; a missing id is `false`, not an error.
  Future<bool> stmmDelete(String id) async {
    final reply = await _callOk(
      'stmm.delete',
      payload: <String, dynamic>{'id': id},
    );
    return _requiredBool(
      reply,
      'deleted',
      message: 'Invalid stmm.delete reply.',
    );
  }

  /// Prune/rebuild short-term memory (`stmm.rebuild`).
  /// Optional [providerId]/[model] override the daemon's active selection;
  /// when omitted the daemon resolves them itself. Returns the counts of days
  /// created, updated, skipped and pruned by the rebuild.
  Future<StmmRebuildResult> stmmRebuild({
    String? providerId,
    String? model,
    String? characterId,
    String? universeId,
  }) async {
    final pid = (providerId ?? '').trim();
    final mdl = (model ?? '').trim();
    final charScope = (characterId ?? '').trim();
    final univScope = (universeId ?? '').trim();
    final payload = <String, dynamic>{};
    if (pid.isNotEmpty) payload['provider_id'] = pid;
    if (mdl.isNotEmpty) payload['model'] = mdl;
    if (charScope.isNotEmpty) payload['character_id'] = charScope;
    if (univScope.isNotEmpty) payload['universe_id'] = univScope;
    final reply = await _callOk('stmm.rebuild', payload: payload);
    int count(String key) {
      final value = _field(reply, key);
      if (value is int) return value;
      if (value is num && value.isFinite) return value.toInt();
      return 0;
    }

    return StmmRebuildResult(
      created: count('created'),
      updated: count('updated'),
      skipped: count('skipped'),
      pruned: count('pruned'),
    );
  }

  /// Rebuild today's short-term summary (`stmm.rebuild_today`).
  Future<StmmRebuildResult> stmmRebuildToday() async {
    final reply = await _callOk('stmm.rebuild_today', payload: const <String, dynamic>{});
    int count(String key) {
      final value = _field(reply, key);
      if (value is int) return value;
      if (value is num && value.isFinite) return value.toInt();
      return 0;
    }

    return StmmRebuildResult(
      created: count('created'),
      updated: count('updated'),
      skipped: count('skipped'),
      pruned: count('pruned'),
    );
  }

  /// Ensure yesterday's short-term summary exists (`stmm.ensure_yesterday`).
  Future<bool> stmmEnsureYesterday() async {
    final reply = await _callOk(
      'stmm.ensure_yesterday',
      payload: const <String, dynamic>{},
    );
    return _requiredBool(
      reply,
      'created',
      message: 'Invalid stmm.ensure_yesterday reply.',
    );
  }

  /// Maximum blocks accepted by one daemon `stmm.upsert` call.
  /// Mirrors `STMM_UPSERT_MAX_BLOCKS` in `crates/anima-daemon/src/gateway.rs`.
  static const int stmmUpsertChunkSize = 100;

  /// Persist short-term summary blocks (`stmm.upsert`), returning the total
  /// `upserted` count across all calls. Blocks use the daemon's wire shape:
  /// `id`, `day` (YYYY-MM-DD), `content`, `tokenEstimate`, `sourceSessionIds`
  /// and `createdAt`. Only fields whose absence would silently write a bad
  /// row are checked here; the daemon remains authoritative for the rest.
  /// An empty batch is never sent, and oversized batches are chunked at the
  /// daemon's per-call cap.
  Future<int> stmmUpsert(List<Map<String, dynamic>> blocks) async {
    if (blocks.isEmpty) return 0;
    final wireBlocks = <Map<String, dynamic>>[];
    for (final block in blocks) {
      final id = block['id'];
      final day = block['day'];
      final content = block['content'];
      final validDay =
          day is String && RegExp(r'^\d{4}-\d{2}-\d{2}$').hasMatch(day);
      if (id is! String ||
          id.trim().isEmpty ||
          !validDay ||
          content is! String ||
          content.trim().isEmpty) {
        throw const DaemonClientException(
          kind: DaemonFailureKind.protocol,
          message:
              'Invalid stmm.upsert block: id, day and content are required.',
        );
      }
      // Only the fields the daemon persists go on the wire; caller-supplied
      // extras must never leak through. Numeric/list fields default like the
      // daemon does when they are missing or malformed.
      final tokenEstimate = block['tokenEstimate'];
      final createdAt = block['createdAt'];
      final sourceSessionIds = block['sourceSessionIds'];
      wireBlocks.add(<String, dynamic>{
        'id': id,
        'day': day,
        'content': content,
        'tokenEstimate': (tokenEstimate is num && tokenEstimate.isFinite)
            ? tokenEstimate.round()
            : 0,
        'sourceSessionIds': (sourceSessionIds is List)
            ? sourceSessionIds.whereType<String>().toList()
            : <String>[],
        'createdAt': (createdAt is num && createdAt.isFinite)
            ? createdAt.round()
            : 0,
      });
    }
    var upserted = 0;
    for (
      var offset = 0;
      offset < wireBlocks.length;
      offset += stmmUpsertChunkSize
    ) {
      final chunk = wireBlocks.sublist(
        offset,
        (offset + stmmUpsertChunkSize).clamp(0, wireBlocks.length),
      );
      final reply = await _callOk(
        'stmm.upsert',
        payload: <String, dynamic>{'blocks': chunk},
      );
      upserted += _requiredInt(reply, 'upserted');
    }
    return upserted;
  }

  /// Create or replace one echo chip (`echo.upsert`). [chipJson] is the
  /// serialized chip payload stored verbatim by the daemon.
  Future<bool> echoUpsert({
    required String id,
    required String characterId,
    required String chipJson,
    String? universeId,
  }) async {
    final univScope = universeId?.trim();
    final reply = await _callOk(
      'echo.upsert',
      payload: <String, dynamic>{
        'id': id,
        'character_id': characterId,
        'chip_json': chipJson,
        if (univScope != null && univScope.isNotEmpty)
          'universe_id': univScope,
      },
    );
    return _requiredBool(reply, 'ok');
  }

  /// List echo chips for [characterId] (`echo.list`), newest first as
  /// stored. Malformed rows are skipped rather than failing the list.
  Future<List<EchoChipInfo>> echoList(
    String characterId, {
    String? universeId,
  }) async {
    final univScope = universeId?.trim();
    final reply = await _callOk(
      'echo.list',
      payload: <String, dynamic>{
        'character_id': characterId,
        if (univScope != null && univScope.isNotEmpty)
          'universe_id': univScope,
      },
    );
    final raw = _objects(reply, 'chips');
    final out = <EchoChipInfo>[];
    for (final row in raw) {
      final chip = _echoChipRow(row);
      if (chip != null) out.add(chip);
    }
    return out;
  }

  /// Delete one echo chip (`echo.delete`). Returns whether a row was
  /// removed; a missing id is `false`, not an error.
  Future<bool> echoDelete(String id) async {
    final reply = await _callOk(
      'echo.delete',
      payload: <String, dynamic>{'id': id},
    );
    return _requiredBool(reply, 'ok');
  }

  static EchoChipInfo? _echoChipRow(Map<String, dynamic> row) {
    final id = row['id'];
    final characterId = row['character_id'];
    final chipJson = row['chip_json'];
    if (id is! String ||
        id.isEmpty ||
        characterId is! String ||
        chipJson is! String) {
      return null;
    }
    return EchoChipInfo(id: id, characterId: characterId, chipJson: chipJson);
  }

  /// Append a long-term journal entry (`journal.append`).
  Future<String> journalAppend(
    String content, {
    String kind = 'note',
    List<double>? embedding,
    String? characterId,
    String? universeId,
  }) async {
    final payload = <String, dynamic>{'content': content, 'kind': kind};
    if (embedding != null && embedding.isNotEmpty) {
      payload['embedding'] = embedding;
    }
    if (characterId != null && characterId.isNotEmpty) {
      payload['character_id'] = characterId;
    }
    if (universeId != null && universeId.isNotEmpty) {
      payload['universe_id'] = universeId;
    }
    final reply = await _callOk(
      'journal.append',
      payload: payload,
    );
    final data = reply.data;
    return (data is Map<String, dynamic> ? data['id'] : null)?.toString() ?? '';
  }

  /// Delete one journal entry (`journal.delete`). Returns whether a row was
  /// removed; a missing id is `false`, not an error.
  Future<bool> journalDelete(String id) async {
    final reply = await _callOk(
      'journal.delete',
      payload: <String, dynamic>{'id': id},
    );
    return _requiredBool(
      reply,
      'deleted',
      message: 'Invalid journal.delete reply.',
    );
  }

  /// Append a system event (`event_log.append`).
  Future<Map<String, dynamic>> eventLogAppend({
    required String category,
    required String type,
    required String source,
    required String textSummary,
    bool? autonomous,
    Map<String, dynamic>? payload,
    bool? inspectable,
  }) async {
    final reply = await _callOk(
      'event_log.append',
      payload: <String, dynamic>{
        'category': category,
        'type': type,
        'source': source,
        'textSummary': textSummary,
        if (autonomous != null) 'autonomous': autonomous,
        if (payload != null) 'payload': payload,
        if (inspectable != null) 'inspectable': inspectable,
      },
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid event_log.append reply.',
      );
    }
    return data;
  }

  /// Recent system events (`event_log.recent`).
  Future<List<Map<String, dynamic>>> eventLogRecent({int limit = 6}) async {
    final reply = await _callOk(
      'event_log.recent',
      payload: <String, dynamic>{'limit': limit},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid event_log.recent reply.',
      );
    }
    final events = data['events'];
    if (events is! List) return const <Map<String, dynamic>>[];
    return events
        .whereType<Map<String, dynamic>>()
        .toList(growable: false);
  }

  /// Clear the event log (`event_log.clear`).
  Future<bool> eventLogClear() async {
    final reply = await _callOk('event_log.clear');
    return _requiredBool(
      reply,
      'ok',
      message: 'Invalid event_log.clear reply.',
    );
  }

  /// Search the long-term journal (`journal.search`).
  ///
  /// [queryEmbedding] is the canonical field name; [embedding] is a deprecated
  /// alias kept for backwards compatibility and resolves to the same payload
  /// key `queryEmbedding`. Prefer [queryEmbedding] in new code.
  Future<List<Map<String, dynamic>>> journalSearch({
    String query = '',
    int limit = 50,
    List<double>? queryEmbedding,
    @Deprecated('Use queryEmbedding instead. Alias for queryEmbedding.')
        List<double>? embedding,
    String? characterId,
    String? universeId,
  }) async {
    final payload = <String, dynamic>{'query': query, 'limit': limit};
    final resolved = queryEmbedding ?? embedding;
    if (resolved != null && resolved.isNotEmpty) {
      if (embedding != null && queryEmbedding == null) {
        if (!_journalSearchEmbeddingAliasWarned) {
          _journalSearchEmbeddingAliasWarned = true;
          // ignore: avoid_print
          print('daemon_client: journalSearch `embedding` alias is deprecated; '
              'use `queryEmbedding`.');
        }
      }
      payload['queryEmbedding'] = resolved;
    }
    if (characterId != null && characterId.isNotEmpty) {
      payload['character_id'] = characterId;
    }
    if (universeId != null && universeId.isNotEmpty) {
      payload['universe_id'] = universeId;
    }
    final reply = await _callOk(
      'journal.search',
      payload: payload,
    );
    return _objects(reply, 'entries');
  }

  /// Whether retrieval/augmented memory is available (`retrieval.status`).
  Future<bool> retrievalStatus() async {
    final reply = await _callOk('retrieval.status');
    final data = reply.data;
    return data is Map<String, dynamic> && data['available'] == true;
  }

  /// Search retrieved memories (`retrieval.search`). Returns an empty list when
  /// the daemon reports retrieval as unavailable.
  Future<List<Map<String, dynamic>>> retrievalSearch(
    String query, {
    int limit = 20,
  }) async {
    final reply = await _callOk(
      'retrieval.search',
      payload: <String, dynamic>{'query': query, 'limit': limit},
    );
    final entries = _objects(reply, 'entries');
    if (entries.isNotEmpty) return entries;
    return _objects(reply, 'results');
  }

  /// Typed `vault.status` payload (availability flag plus vault statistics), or
  /// `null` when the daemon replies without an object payload. Mirrors
  /// [`retrievalStatus`] as a thin wrapper over the raw verb.
  Future<Map<String, dynamic>?> vaultStatus() async {
    final reply = await _callOk('vault.status');
    final data = reply.data;
    return data is Map<String, dynamic> ? data : null;
  }

  /// Read-only policy describing which config/storage keys are treated as
  /// secrets (`vault.secret_key_policy`). Returns the daemon's raw policy map.
  Future<Map<String, dynamic>> vaultSecretKeyPolicy() async {
    final reply = await _callOk('vault.secret_key_policy');
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid vault.secret_key_policy reply.',
      );
    }
    return data;
  }

  /// Content domains the gateway accepts for a vault archive. `providers`
  /// carries API credentials and must never be sent over this wire.
  static const Set<String> vaultArchiveDomains = <String>{
    'characters',
    'chats',
    'memory',
  };

  /// Collect a ZIP archive of the selected vault domains
  /// (`vault.archive.collect`). The reply carries base64 bytes; the daemon
  /// itself refuses unknown domains, and the client rejects them before the
  /// request reaches the socket.
  Future<VaultArchive> vaultArchiveCollect(List<String> domains) async {
    if (domains.isEmpty ||
        domains.any((d) => !vaultArchiveDomains.contains(d))) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Unsupported vault archive domains.',
      );
    }
    final reply = await _callOk(
      'vault.archive.collect',
      payload: <String, dynamic>{'domains': domains},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic> || data['archive'] is! String) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid vault.archive.collect reply.',
      );
    }
    return VaultArchive(
      archive: data['archive'] as String,
      bytes: _requiredInt(reply, 'bytes'),
      domains: _strings(reply, 'domains'),
    );
  }

  /// Inspect an archive without decoding its contents (`vault.archive.inspect`).
  /// Companions are reduced to a count: names are user data and are never
  /// rendered by the UI.
  Future<VaultArchiveInspection> vaultArchiveInspect(String archive) async {
    final reply = await _callOk(
      'vault.archive.inspect',
      payload: <String, dynamic>{'archive': archive},
    );
    final rawNames = _field(reply, 'companionNames');
    if (rawNames is! List || rawNames.any((name) => name is! String)) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid companionNames in ${reply.action} reply.',
      );
    }
    final createdAt = _field(reply, 'createdAt');
    if (createdAt != null &&
        !(createdAt is num &&
            createdAt.isFinite &&
            createdAt.truncate() == createdAt)) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid createdAt in ${reply.action} reply.',
      );
    }
    return VaultArchiveInspection(
      format: _requiredString(reply, 'format'),
      version: _requiredInt(reply, 'version'),
      createdAt: (createdAt as num?)?.toInt(),
      includesSecrets: _requiredBool(reply, 'includesSecrets'),
      domains: _requiredObjects(reply, 'domains'),
      sessionCount: _requiredInt(reply, 'sessionCount'),
      messageCount: _requiredInt(reply, 'messageCount'),
      companionCount: rawNames.length,
    );
  }

  /// Apply a verified, secret-free archive (`vault.archive.apply`). This verb
  /// is action-gated on the daemon; a denial is promoted to an exception.
  Future<VaultArchiveApplyResult> vaultArchiveApply(String archive) async {
    final reply = await _callOk(
      'vault.archive.apply',
      payload: <String, dynamic>{'archive': archive},
    );
    return VaultArchiveApplyResult(
      sessionsInserted: _requiredInt(reply, 'sessionsInserted'),
      sessionsSkipped: _requiredInt(reply, 'sessionsSkipped'),
      messagesInserted: _requiredInt(reply, 'messagesInserted'),
      messagesSkipped: _requiredInt(reply, 'messagesSkipped'),
      summariesInserted: _requiredInt(reply, 'summariesInserted'),
      journalEntriesInserted: _requiredInt(reply, 'journalEntriesInserted'),
      applied: _strings(reply, 'applied'),
      notApplied: _strings(reply, 'notApplied'),
    );
  }

  /// Extract inline media and scrub it from messages (`sessions.media.scrub`).
  /// A pre-scrub backup is written only when [createBackup] is true.
  Future<SessionMediaScrubResult> sessionsMediaScrub({
    required bool createBackup,
  }) async {
    final reply = await _callOk(
      'sessions.media.scrub',
      payload: <String, dynamic>{'createBackup': createBackup},
    );
    final backupPath = _field(reply, 'backupPath');
    if (backupPath != null && backupPath is! String) {
      throw DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid backupPath in ${reply.action} reply.',
      );
    }
    return SessionMediaScrubResult(
      imagesFound: _requiredInt(reply, 'imagesFound'),
      bytesExtracted: _requiredInt(reply, 'bytesExtracted'),
      sessionsScanned: _requiredInt(reply, 'sessionsScanned'),
      backupPath: backupPath as String?,
    );
  }

  /// Synthesize speech through the daemon's `speech.synthesize` verb
  /// (OpenAI-compatible family). Returns the daemon reply map, which contains
  /// at least `audio` (base64-encoded bytes) and `bytes`.
  Future<Map<String, dynamic>> speechSynthesize({
    required String providerId,
    required String text,
    String? voice,
    String? model,
    String? apiKey,
    String? baseUrl,
    double? speed,
    double? pitch,
    String? responseFormat,
    Map<String, dynamic>? extra,
  }) async {
    if (providerId.trim().isEmpty || isRetiredProvider(providerId)) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.rpc,
        message: 'Choose a supported speech provider.',
      );
    }
    // Pinned to gateway `speech.synthesize` payload keys (snake_case):
    // provider_id, api_key, base_url, response_format. Do not rename.
    final payload = <String, dynamic>{
      'provider_id': providerId,
      'text': text,
    };
    if (voice != null) payload['voice'] = voice;
    if (model != null) payload['model'] = model;
    if (apiKey != null) payload['api_key'] = apiKey;
    if (baseUrl != null) payload['base_url'] = baseUrl;
    if (speed != null) payload['speed'] = speed;
    if (pitch != null) payload['pitch'] = pitch;
    if (responseFormat != null) payload['response_format'] = responseFormat;
    if (extra != null) payload['extra'] = extra;
    final reply = await _callOk('speech.synthesize', payload: payload);
    final data = reply.data;
    if (data is Map<String, dynamic>) return data;
    throw const DaemonClientException(
      kind: DaemonFailureKind.protocol,
      message: 'Invalid speech.synthesize reply.',
    );
  }

  /// Resolve the saved cloud selector before consent. An older host may
  /// ignore dictationReview and return an ordinary account with config;
  /// never accept that as evidence it will enforce the guard at Finish.
  Future<DictationAccount> reviewDictationAccount(String providerId) async {
    if (!supportsTranscription(providerId) || providerId.trim() == 'whisper-local') {
      throw _invalidDictationAccount;
    }
    const action = 'providers.get_instance';
    final reply = await _callOk(action, payload: {
      'providerId': providerId,
      'dictationReview': true,
    });
    final data = reply.data;
    if (reply.action != action || data is! Map<String, dynamic> || data.length != 5 ||
        data['guardedTranscription'] != true || data['enabled'] != true) {
      throw _invalidDictationAccount;
    }
    final id = data['id'];
    final instance = data['instanceId'];
    final updatedAt = data['updatedAt'];
    if (id is! String || id.contains(':') || instance is! String || instance == '*' ||
        updatedAt is! int) {
      throw _invalidDictationAccount;
    }
    final exact = '$id:${instance.isEmpty ? '*' : instance}';
    if (!_matchesDictationAccount(providerId, exact, updatedAt)) throw _invalidDictationAccount;
    return (selector: exact, updatedAt: updatedAt);
  }

  /// Transcribe a file [path] or base64 [audio]/[data]. Cloud dictation
  /// includes both reviewed fields alongside the original [providerId];
  /// local Whisper and legacy batch requests omit both.
  Future<String> sttTranscribe({
    String? path,
    String? audio,
    String? data,
    int? sampleRate,
    String? language,
    String? providerId,
    String? expectedProviderId,
    int? expectedUpdatedAt,
    String? model,
  }) async {
    // No hint is the existing local WAV path. Never turn an explicit stale
    // selection into a default provider or send its audio for resolution.
    // Reject impossible requests before even serializing the audio. The final
    // check in call() includes escaping, non-ASCII metadata and the actual id.
    if ((audio?.length ?? 0) + (data?.length ?? 0) + (path?.length ?? 0) +
        (language?.length ?? 0) + (model?.length ?? 0) + (providerId?.length ?? 0) +
        (expectedProviderId?.length ?? 0) >= _maxTranscriptionFrame) {
      throw _oversizeTranscription;
    }
    if ((expectedProviderId != null || expectedUpdatedAt != null) &&
        !_matchesDictationAccount(providerId, expectedProviderId, expectedUpdatedAt)) {
      throw _invalidDictationAccount;
    }
    if (providerId != null) {
      final error = transcriptionSelectionError(providerId, model);
      if (error != null) {
        throw DaemonClientException(kind: DaemonFailureKind.rpc, message: error);
      }
    }
    final payload = <String, dynamic>{};
    if (path != null) payload['path'] = path;
    if (audio != null) payload['audio'] = audio;
    if (data != null) payload['data'] = data;
    if (sampleRate != null) payload['sample_rate'] = sampleRate;
    if (language != null) payload['language'] = language;
    if (providerId != null) payload['providerId'] = providerId;
    if (expectedProviderId != null) payload['expectedProviderId'] = expectedProviderId;
    if (expectedUpdatedAt != null) payload['expectedUpdatedAt'] = expectedUpdatedAt;
    if (model != null) payload['model'] = model;
    final reply = await _callOk('stt.transcribe', payload: payload);
    final d = reply.data;
    if (d is Map<String, dynamic>) {
      final text = d['text'];
      if (text is String) return text;
    }
    throw const DaemonClientException(
      kind: DaemonFailureKind.protocol,
      message: 'Invalid stt.transcribe reply.',
    );
  }

  /// Bounded one-shot completion (`llm.complete`): caller [messages] over a
  /// daemon-resolved provider. [providerId] / [model] are optional hints; the
  /// daemon rejects client-supplied credentials. Null optionals are omitted.
  Future<LlmCompleteResult> llmComplete({
    required List<Map<String, dynamic>> messages,
    String? providerId,
    String? model,
    Map<String, dynamic>? schema,
    String? responseFormat,
    double? temperature,
    int? maxTokens,
    int? timeoutMs,
  }) async {
    final payload = <String, dynamic>{'messages': messages};
    if (providerId != null) payload['providerId'] = providerId;
    if (model != null) payload['model'] = model;
    if (schema != null) payload['schema'] = schema;
    if (responseFormat != null) payload['responseFormat'] = responseFormat;
    if (temperature != null && temperature.isFinite) {
      payload['temperature'] = temperature;
    }
    if (maxTokens != null) payload['maxTokens'] = maxTokens;
    if (timeoutMs != null) payload['timeoutMs'] = timeoutMs;
    final reply = await _callOk('llm.complete', payload: payload);
    final finishReason = _field(reply, 'finishReason');
    if (finishReason != null && finishReason is! String) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid finishReason in llm.complete reply.',
      );
    }
    return LlmCompleteResult(
      text: _requiredString(reply, 'text'),
      json: _field(reply, 'json'),
      finishReason: finishReason as String?,
      providerId: _requiredString(reply, 'providerId'),
      model: _requiredString(reply, 'model'),
    );
  }

  /// Describe one image (`vision.describe`): path-free base64 [imageB64]
  /// bytes (no data-URL prefix) and [mimeType] over a daemon-resolved
  /// provider. [providerId] / [model] are optional hints; the daemon rejects
  /// client-supplied credentials. Null optionals are omitted.
  Future<VisionDescribeResult> visionDescribe({
    required String imageB64,
    required String mimeType,
    String? providerId,
    String? model,
    String? prompt,
    int? timeoutMs,
  }) async {
    final payload = <String, dynamic>{
      'imageB64': imageB64,
      'mimeType': mimeType,
    };
    if (providerId != null) payload['providerId'] = providerId;
    if (model != null) payload['model'] = model;
    if (prompt != null) payload['prompt'] = prompt;
    if (timeoutMs != null) payload['timeoutMs'] = timeoutMs;
    final reply = await _callOk('vision.describe', payload: payload);
    final finishReason = _field(reply, 'finishReason');
    if (finishReason != null && finishReason is! String) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid finishReason in vision.describe reply.',
      );
    }
    return VisionDescribeResult(
      caption: _requiredString(reply, 'caption'),
      finishReason: finishReason as String?,
      providerId: _requiredString(reply, 'providerId'),
      model: _requiredString(reply, 'model'),
    );
  }

  /// One page of character cards (`cards.list`). The daemon's keyset cursor
  /// `{updatedAt, rowId}` is forwarded verbatim; older daemons without a
  /// cursor still get a synthesized numeric offset.
  Future<ListPage<Map<String, dynamic>>> cardsListPage({
    int limit = 50,
    Object? cursor,
  }) async {
    final reply = await _callOk(
      'cards.list',
      payload: <String, dynamic>{
        'limit': limit,
        if (cursor != null) 'cursor': cursor,
      },
    );
    final items = _objects(reply, 'cards');
    final truncated = _field(reply, 'truncated') == true;
    final nextCursor = _listPageCursor(reply, items.length, cursor, truncated);
    return ListPage(items: items, truncated: truncated, nextCursor: nextCursor);
  }

  /// Bare-list view of [cardsListPage].
  Future<List<Map<String, dynamic>>> cardsList({int limit = 50}) async =>
      (await cardsListPage(limit: limit)).items;

  /// One character card, or `null` when the daemon has no such card (`cards.get`).
  Future<Map<String, dynamic>?> cardsGet(String id) async {
    final reply = await _callOk(
      'cards.get',
      payload: <String, dynamic>{'id': id},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) return null;
    final card = data['card'];
    return card is Map<String, dynamic> ? card : null;
  }

  /// Export a character card (`cards.export`).
  ///
  /// Returns the card data as JSON text (or base64 PNG when the card carries
  /// an image), ready to be saved to a file.
  Future<String> cardsExport(String id) async {
    final reply = await _callOk(
      'cards.export',
      payload: <String, dynamic>{'id': id},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.export reply.',
      );
    }
    final json = data['json'];
    if (json is String) return json;
    final card = data['card'];
    if (card is Map<String, dynamic>) return jsonEncode(card);
    final png = data['pngBase64'];
    if (png is String) return png;
    throw const DaemonClientException(
      kind: DaemonFailureKind.protocol,
      message: 'Invalid cards.export reply.',
    );
  }

  /// Create a character card (`cards.create`).
  Future<CardWriteResult> cardsCreate({
    required String name,
    required Map<String, dynamic> document,
  }) async {
    final reply = await _callOk(
      'cards.create',
      payload: <String, dynamic>{'name': name, 'document': document},
    );
    return _cardWriteResult(reply, fallbackName: name);
  }

  /// Atomically create the onboarding starter card and mark onboarding
  /// completed (`onboarding.commit_starter`).
  Future<CardWriteResult> onboardingCommitStarter({
    required String name,
    required Map<String, dynamic> document,
  }) async {
    final reply = await _callOk(
      'onboarding.commit_starter',
      payload: <String, dynamic>{'name': name, 'document': document},
    );
    return _cardWriteResult(reply, fallbackName: name);
  }

  /// Update a character card (`cards.update`).
  Future<CardWriteResult> cardsUpdate({
    required String id,
    required String? name,
    required Map<String, dynamic> document,
  }) async {
    final reply = await _callOk(
      'cards.update',
      payload: <String, dynamic>{'id': id, 'name': name, 'document': document},
    );
    final updated = _field(reply, 'updated') == true;
    if (!updated) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.update reply.',
      );
    }
    return CardWriteResult(
      id: id,
      name:
          name ??
          (document['name'] is String ? document['name'] as String : ''),
      updated: true,
    );
  }

  /// Daemon-owned local metadata (liked/bookmarked) for one card
  /// (`cards.metadata`).
  Future<({String id, bool liked, bool bookmarked})> cardsMetadata(
    String id,
  ) async {
    final reply = await _callOk(
      'cards.metadata',
      payload: <String, dynamic>{'id': id},
    );
    return _cardMetadata(reply);
  }

  /// Explicitly set both local metadata flags for one card
  /// (`cards.metadata.set`). Both flags are always sent: the daemon never
  /// flips a bit on its own, so a stale client cannot cause an unintended
  /// toggle.
  Future<({String id, bool liked, bool bookmarked})> cardsMetadataSet(
    String id, {
    required bool liked,
    required bool bookmarked,
  }) async {
    final reply = await _callOk(
      'cards.metadata.set',
      payload: <String, dynamic>{
        'id': id,
        'liked': liked,
        'bookmarked': bookmarked,
      },
    );
    return _cardMetadata(reply);
  }

  static ({String id, bool liked, bool bookmarked}) _cardMetadata(
    RpcReply reply,
  ) {
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.metadata reply.',
      );
    }
    final id = data['id'];
    final liked = data['liked'];
    final bookmarked = data['bookmarked'];
    if (id is! String || liked is! bool || bookmarked is! bool) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.metadata reply.',
      );
    }
    return (id: id, liked: liked, bookmarked: bookmarked);
  }

  /// Import a character card (`cards.import`).
  Future<CardImportResult> cardsImport({
    Map<String, dynamic>? card,
    String? pngBase64,
  }) async {
    if (card == null && pngBase64 == null) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'cards.import needs either a card document or pngBase64.',
      );
    }
    final payload = <String, dynamic>{
      if (card != null) 'card': card,
      if (pngBase64 != null) 'pngBase64': pngBase64,
    };
    final reply = await _callOk('cards.import', payload: payload);
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.import reply.',
      );
    }
    return CardImportResult(
      id: _requiredString(reply, 'id'),
      name: _requiredString(reply, 'name'),
      renamed: data['renamed'] == true,
    );
  }

  /// Delete a character card (`cards.delete`).
  Future<bool> cardsDelete(String id) async {
    final reply = await _callOk(
      'cards.delete',
      payload: <String, dynamic>{'id': id},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic> || data['deleted'] is! bool) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid cards.delete reply.',
      );
    }
    return data['deleted'] as bool;
  }

  /// Replace a card's `extensions.airi.outfits` array (`cards.outfits.set`).
  ///
  /// Splices [outfits] into the stored card document as-is, preserving every
  /// sibling key, and returns the applied outfits array. The daemon rejects a
  /// non-array or an array with non-object items before any write. Called by
  /// the outfit editor in `cards_screen.dart`.
  Future<List<Map<String, dynamic>>> cardsOutfitsSet(
    String id,
    List<Map<String, dynamic>> outfits,
  ) async {
    final reply = await _callOk(
      'cards.outfits.set',
      payload: <String, dynamic>{'id': id, 'outfits': outfits},
    );
    return _requiredObjects(reply, 'outfits');
  }

  static CardWriteResult _cardWriteResult(
    RpcReply reply, {
    required String fallbackName,
  }) {
    final rawUpdated = _field(reply, 'updated');
    final updated = rawUpdated is bool ? rawUpdated : false;
    return CardWriteResult(
      id: _requiredString(reply, 'id'),
      name: _field(reply, 'name') is String
          ? _field(reply, 'name') as String
          : fallbackName,
      updated: updated,
    );
  }

  /// One page of chat sessions (`sessions.list`). The daemon's keyset cursor
  /// `{updatedAt, rowId}` is forwarded verbatim; older daemons without a
  /// cursor still get a synthesized numeric offset.
  Future<ListPage<Map<String, dynamic>>> sessionsListPage({
    int limit = 50,
    Object? cursor,
  }) async {
    final reply = await _callOk(
      'sessions.list',
      payload: <String, dynamic>{
        'limit': limit,
        if (cursor != null) 'cursor': cursor,
      },
    );
    final items = _objects(reply, 'sessions');
    final truncated = _field(reply, 'truncated') == true;
    return ListPage(
      items: items,
      truncated: truncated,
      nextCursor: _listPageCursor(reply, items.length, cursor, truncated),
    );
  }

  /// Bare-list view of [sessionsListPage].
  Future<List<Map<String, dynamic>>> sessionsList() async =>
      (await sessionsListPage()).items;

  /// JSONL export of one chat session (`sessions.export`).
  Future<String> sessionsExport(String sessionId) async {
    final reply = await _callOk(
      'sessions.export',
      payload: <String, dynamic>{'session_id': sessionId},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic> || data['jsonl'] is! String) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid sessions.export reply.',
      );
    }
    return data['jsonl'] as String;
  }

  /// Delete one chat session and its messages (`sessions.delete`).
  ///
  /// Returns whether the session existed. A missing session is `false`, not an
  /// error, so callers can treat a stale row as an idempotent delete.
  Future<bool> sessionsDelete(String sessionId) async {
    final reply = await _callOk(
      'sessions.delete',
      payload: <String, dynamic>{'sessionId': sessionId},
    );
    final data = reply.data;
    if (data is! Map<String, dynamic> || data['deleted'] is! bool) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid sessions.delete reply.',
      );
    }
    return data['deleted'] as bool;
  }

  /// Fork one chat session into a new session (`sessions.fork`).
  ///
  /// Copies the source's message prefix `[0, atIndex)` into a fresh session
  /// with new message ids; [atIndex] omitted (null) forks the whole history,
  /// matching the daemon's optional-`atIndex` contract. Returns the new
  /// session id.
  Future<String> sessionsFork(
    String sessionId, {
    int? atIndex,
  }) async {
    final reply = await _callOk(
      'sessions.fork',
      payload: <String, dynamic>{
        'session_id': sessionId,
        if (atIndex != null) 'at_index': atIndex,
      },
    );
    return _requiredString(reply, 'session_id');
  }

  /// Persist the active session id (`sessions.activate`).
  ///
  /// With [sessionId] the daemon validates it before writing; with none it
  /// heals an absent/orphaned stored choice to the busiest session. Returns
  /// the resolved active session id.
  Future<String> sessionsActivate([String? sessionId]) async {
    final reply = await _callOk(
      'sessions.activate',
      payload: <String, dynamic>{
        if (sessionId != null) 'session_id': sessionId,
      },
    );
    return _requiredString(reply, 'session_id');
  }

  /// Retag a session with a universe id (`sessions.universe.set`).
  ///
  /// Rewrites only the `universeId` key in the session metadata blob,
  /// preserving sibling keys. Returns the applied universe id.
  Future<String> sessionsUniverseSet(
    String sessionId,
    String universeId,
  ) async {
    final reply = await _callOk(
      'sessions.universe.set',
      payload: <String, dynamic>{
        'session_id': sessionId,
        'universe_id': universeId,
      },
    );
    return _requiredString(reply, 'universe_id');
  }
  /// Heuristic auto-title for a session (`sessions.auto_title`).
  ///
  /// Derives a title from the first user/assistant message and persists it.
  /// Returns the applied title.
  Future<String> sessionsAutoTitle(String sessionId) async {
    final reply = await _callOk(
      'sessions.auto_title',
      payload: <String, dynamic>{'session_id': sessionId},
    );
    return _requiredString(reply, 'title');
  }

  /// Alias mirroring the short call site name used by some screens.
  Future<String> autoTitle(String sessionId) => sessionsAutoTitle(sessionId);

  /// Retag a session with a character id (`sessions.character.set`).
  ///
  /// Rewrites only the `characterId` key in the session metadata blob,
  /// preserving sibling keys. Returns the applied character id.
  Future<String> sessionsCharacterSet(
    String sessionId,
    String characterId,
  ) async {
    final reply = await _callOk(
      'sessions.character.set',
      payload: <String, dynamic>{
        'session_id': sessionId,
        'character_id': characterId,
      },
    );
    return _requiredString(reply, 'character_id');
  }

  /// Import one JSONL snapshot (`sessions.import`). [SessionImportResult]
  /// carries the lowercase wire status verbatim; only `applied` counts as
  /// success for callers, but every status is returned, never thrown.
  Future<SessionImportResult> sessionsImport(String jsonl) async {
    final reply = await _callOk(
      'sessions.import',
      payload: <String, dynamic>{'jsonl': jsonl},
    );
    final status = _field(reply, 'status')?.toString() ?? 'unknown';
    final revision = _field(reply, 'revision');
    return SessionImportResult(
      status: status,
      revision: revision is num ? revision.toInt() : null,
    );
  }

  /// Create a chat session (`sessions.create`).
  ///
  /// [title] defaults to "New chat" daemon-side when absent or blank;
  /// [characterId] / [universeId] are stamped into the session metadata and
  /// win over caller-supplied [metadata] keys. Returns the new session row.
  Future<SessionCreateResult> sessionsCreate({
    String? title,
    String? characterId,
    String? universeId,
    Map<String, dynamic>? metadata,
  }) async {
    final payload = <String, dynamic>{};
    if (title != null) payload['title'] = title;
    if (characterId != null) payload['characterId'] = characterId;
    if (universeId != null) payload['universeId'] = universeId;
    if (metadata != null) payload['metadata'] = metadata;
    final reply = await _callOk('sessions.create', payload: payload);
    final storedMetadata = _field(reply, 'metadata');
    if (storedMetadata is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid metadata in sessions.create reply.',
      );
    }
    return SessionCreateResult(
      sessionId: _requiredString(reply, 'sessionId'),
      title: _requiredString(reply, 'title'),
      createdAt: _requiredInt(reply, 'createdAt'),
      updatedAt: _requiredInt(reply, 'updatedAt'),
      metadata: storedMetadata,
    );
  }


  // --- MCP bridge -----------------------------------------------------------
  // `mcp.config.get` / `mcp.status` are secret-free daemon projections;
  // `mcp.config.set` takes the same PATCH shape as `settings.set('mcp', …)`
  // and answers `{ok: true}` without echoing the stored credentials.

  /// Registered MCP servers from the daemon's registry (`mcp.list_servers`).
  ///
  /// [baseUrl] overrides the daemon's registry URL; it is only forwarded when
  /// set so the daemon default stays in one place.
  Future<List<Map<String, dynamic>>> mcpListServers({
    String? query,
    String? baseUrl,
    int limit = 50,
  }) async {
    final reply = await _callOk(
      'mcp.list_servers',
      payload: <String, dynamic>{
        if (query != null && query.isNotEmpty) 'query': query,
        if (baseUrl != null && baseUrl.isNotEmpty) 'base_url': baseUrl,
        'limit': limit,
      },
    );
    return _objects(reply, 'servers');
  }

  /// Tools exposed by one MCP server (`mcp.tools_list`).
  ///
  /// The daemon spawns or connects to the server itself, so the payload
  /// carries the transport target rather than a stored server name:
  /// [command]/[args]/[env] for stdio, [url] (plus [token] for a bearer) for
  /// http. [transport] defaults to the daemon's `stdio` when omitted.
  Future<List<Map<String, dynamic>>> mcpToolsList({
    String? command,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? url,
    String? token,
    String? transport,
  }) async {
    final reply = await _callOk(
      'mcp.tools_list',
      payload: <String, dynamic>{
        if (command != null) 'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (url != null) 'url': url,
        if (token != null) 'token': token,
        if (transport != null) 'transport': transport,
      },
    );
    return _objects(reply, 'tools');
  }

  /// Secret-free MCP config (`mcp.config.get`), keyed by server name.
  Future<Map<String, dynamic>> mcpConfigGet() async {
    final reply = await _callOk('mcp.config.get');
    final data = reply.data;
    return data is Map<String, dynamic> ? data : const <String, dynamic>{};
  }

  /// Patch the daemon-owned MCP config (`mcp.config.set`). The reply is
  /// `{ok: true}` only; the stored credentials are never echoed back.
  Future<bool> mcpConfigSet(Map<String, dynamic> patch) async {
    final reply = await _callOk('mcp.config.set', payload: patch);
    final data = reply.data;
    return data is Map<String, dynamic> && data['ok'] == true;
  }

  /// Names of the enabled MCP servers (`mcp.status`).
  Future<List<String>> mcpStatus() async {
    final reply = await _callOk('mcp.status');
    return _strings(reply, 'servers');
  }

  /// Invoke one tool on an MCP server (`mcp.tools_call`).
  ///
  /// The payload carries the same transport target as [mcpToolsList]
  /// ([command]/[args]/[env] for stdio, [url]/[token] for http) plus the
  /// [tool] name and [arguments] map. The reply is the daemon's tool result:
  /// flattened `text`, a typed `content` array, `structuredContent`, and an
  /// `isError` flag.
  Future<McpToolCallResult> mcpToolsCall({
    required String tool,
    Map<String, dynamic> arguments = const <String, dynamic>{},
    String? command,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? url,
    String? token,
    String? transport,
  }) async {
    final reply = await _callOk(
      'mcp.tools_call',
      payload: <String, dynamic>{
        'tool': tool,
        'arguments': arguments,
        if (command != null) 'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (url != null) 'url': url,
        if (token != null) 'token': token,
        if (transport != null) 'transport': transport,
      },
    );
    final data = reply.data;
    if (data is! Map<String, dynamic>) {
      throw const DaemonClientException(
        kind: DaemonFailureKind.protocol,
        message: 'Invalid mcp.tools_call reply.',
      );
    }
    final text = data['text'];
    final content = data['content'];
    return McpToolCallResult(
      text: text is String ? text : '',
      content: content is List
          ? content.whereType<Map<String, dynamic>>().toList(growable: false)
          : const <Map<String, dynamic>>[],
      structuredContent: data['structuredContent'],
      isError: data['isError'] == true,
    );
  }

  /// Connectivity probe for one MCP server (`mcp.test`).
  ///
  /// The daemon initializes the server and lists its tools, then answers a
  /// secret-free `{ok: true, toolCount: n}`; neither tool payloads nor
  /// credentials cross the wire. Returns the reported tool count.
  Future<int> mcpTest({
    String? command,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? url,
    String? token,
    String? transport,
  }) async {
    final reply = await _callOk(
      'mcp.test',
      payload: <String, dynamic>{
        if (command != null) 'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (url != null) 'url': url,
        if (token != null) 'token': token,
        if (transport != null) 'transport': transport,
      },
    );
    return _requiredInt(reply, 'toolCount');
  }

  // --- Discord lifecycle ----------------------------------------------------
  // Start/stop flip a daemon-local flag and answer `{ok: true}`; the status
  // read is a token-free projection. No token argument is ever sent or echoed.

  /// Current Discord lifecycle status (`discord.status`).
  ///
  /// [running] is whether the daemon-local lifecycle is started; [hasToken]
  /// is whether a non-empty bot token is stored, without revealing it.
  Future<DiscordStatus> discordStatus() async {
    final reply = await _callOk('discord.status');
    return DiscordStatus(
      running: _requiredBool(reply, 'running'),
      // Pinned to gateway `discord.status` reply field `hasToken` (camelCase,
      // matching wire.rs `DiscordStatusReply` and `discord_status.reply.json`).
      hasToken: _requiredBool(reply, 'hasToken'),
    );
  }

  /// Start the daemon-local Discord lifecycle (`discord.start`).
  /// (STUB: flag only, no login)
  Future<bool> discordStart() async => _okReply(await _callOk('discord.start'));

  /// Stop the daemon-local Discord lifecycle (`discord.stop`).
  /// (STUB: flag only, no login)
  Future<bool> discordStop() async => _okReply(await _callOk('discord.stop'));

  static bool _okReply(RpcReply reply) {
    final data = reply.data;
    return data is Map<String, dynamic> && data['ok'] == true;
  }

  // --- ACP ------------------------------------------------------------------

  /// Registered ACP agents (`acp.list_agents`).
  ///
  /// The daemon reads its persistent agent registry (acp.json) and answers
  /// {agents: [...]}; a missing registry reads as an empty list.
  Future<List<Map<String, dynamic>>> acpListAgents() async {
    final reply = await _callOk('acp.list_agents');
    return _objects(reply, 'agents');
  }

  /// Sessions of one ACP agent (`acp.list_sessions`). [command] is required:
  /// the daemon spawns the agent process to ask it.
  Future<List<Map<String, dynamic>>> acpListSessions({
    required String command,
    List<String> args = const <String>[],
    Map<String, String>? env,
  }) async {
    final reply = await _callOk(
      'acp.list_sessions',
      payload: <String, dynamic>{
        'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
      },
    );
    return _objects(reply, 'sessions');
  }

  /// Run an ACP agent end-to-end (`acp.run`): spawn [command], open a
  /// fresh session, send [prompt], and return the daemon's result
  /// (`sessionId`, `stopReason`, `finalText`, `updateCount`, `updates`).
  Future<Map<String, dynamic>> acpRun({
    required String command,
    required String prompt,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    final reply = await _callOk(
      'acp.run',
      payload: <String, dynamic>{
        'command': command,
        'prompt': prompt,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
        'permission_policy': permissionPolicy,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Prompt an ACP agent (`acp.prompt`): send [prompt] and return the
  /// daemon's result (`sessionId`, `stopReason`, `finalText`, `updateCount`).
  ///
  /// With a non-empty [sessionId], the daemon routes the turn to that
  /// existing live registry handle — [command] is omitted (and ignored
  /// there) and no session is respawned. Without one, the legacy
  /// fresh-session spawn needs a non-empty [command]. Supplying neither
  /// fails closed locally with an [ArgumentError] instead of sending a
  /// payload the daemon could only reject.
  Future<Map<String, dynamic>> acpPrompt({
    String? command,
    String? sessionId,
    required String prompt,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    final hasSession = sessionId != null && sessionId.isNotEmpty;
    final hasCommand = command != null && command.isNotEmpty;
    if (!hasSession && !hasCommand) {
      throw ArgumentError('acpPrompt requires a sessionId or a command');
    }
    final reply = await _callOk(
      'acp.prompt',
      payload: <String, dynamic>{
        if (hasSession) 'session_id': sessionId,
        if (!hasSession && hasCommand) 'command': command,
        'prompt': prompt,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
        'permission_policy': permissionPolicy,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic> ? data : const <String, dynamic>{};
  }

  /// Cancel an in-flight ACP turn (`acp.cancel`) for the live session
  /// [sessionId] held by the daemon's ACP registry; an unknown handle is a
  /// typed error. [command] is accepted for compatibility and ignored by
  /// the daemon. Returns whether the daemon acknowledged the cancel.
  Future<bool> acpCancel({
    required String sessionId,
    String? command,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? cwd,
  }) async {
    final reply = await _callOk(
      'acp.cancel',
      payload: <String, dynamic>{
        'session_id': sessionId,
        if (command != null && command.isNotEmpty) 'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
      },
    );
    final data = reply.data;
    if (data is Map<String, dynamic>) {
      return data['ok'] == true;
    }
    return reply.ok;
  }

  /// Answer a pending ACP permission request (`acp.answer_permission`):
  /// sends [decision] (`allow_once`, `allow_session`, or `reject`; the
  /// daemon also accepts `allow`, `allow-session`, `reject_once`, `deny`)
  /// for [requestId] and returns the daemon's `{ok, requestId, decision}`
  /// echo.
  Future<AcpAnswerPermissionResult> acpAnswerPermission({
    required String requestId,
    required String decision,
  }) async {
    final reply = await _callOk(
      'acp.answer_permission',
      payload: <String, dynamic>{
        'requestId': requestId,
        'decision': decision,
      },
    );
    final data = reply.data;
    if (data is Map<String, dynamic>) {
      return AcpAnswerPermissionResult(
        ok: data['ok'] == true,
        requestId: (data['requestId'] ?? requestId).toString(),
        decision: (data['decision'] ?? decision).toString(),
      );
    }
    return AcpAnswerPermissionResult(
      ok: reply.ok,
      requestId: requestId,
      decision: decision,
    );
  }

  /// Create an ACP session (`acp.create_session`): spawn [command] and open
  /// a fresh session, returning the daemon's result (`sessionId`). The
  /// session stays live in the daemon's ACP registry for later prompts.
  Future<Map<String, dynamic>> acpCreateSession({
    required String command,
    List<String> args = const <String>[],
    Map<String, String>? env,
    String? cwd,
    String permissionPolicy = 'auto-all',
  }) async {
    final reply = await _callOk(
      'acp.create_session',
      payload: <String, dynamic>{
        'command': command,
        if (args.isNotEmpty) 'args': args,
        if (env != null && env.isNotEmpty) 'env': env,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
        'permission_policy': permissionPolicy,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Load an existing ACP session (`acp.load_session`) for [sessionId];
  /// [cwd] is forwarded only when non-empty. Returns the setup reply
  /// (`sessionId`, `updateCount`, `updates`, `modes`, `configOptions`).
  Future<Map<String, dynamic>> acpLoadSession({
    required String sessionId,
    String? cwd,
  }) async {
    final reply = await _callOk(
      'acp.load_session',
      payload: <String, dynamic>{
        'session_id': sessionId,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Resume a suspended ACP session (`acp.resume_session`); same payload
  /// and setup reply shape as [acpLoadSession].
  Future<Map<String, dynamic>> acpResumeSession({
    required String sessionId,
    String? cwd,
  }) async {
    final reply = await _callOk(
      'acp.resume_session',
      payload: <String, dynamic>{
        'session_id': sessionId,
        if (cwd != null && cwd.isNotEmpty) 'cwd': cwd,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Close the live ACP session (`acp.close_session`). The reply carries
  /// `acknowledged` and a nullable `refusal` when the agent refuses.
  Future<Map<String, dynamic>> acpCloseSession({
    required String sessionId,
  }) async {
    final reply = await _callOk(
      'acp.close_session',
      payload: <String, dynamic>{'session_id': sessionId},
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Delete the ACP session (`acp.delete_session`); same acknowledged /
  /// refusal reply shape as [acpCloseSession].
  Future<Map<String, dynamic>> acpDeleteSession({
    required String sessionId,
  }) async {
    final reply = await _callOk(
      'acp.delete_session',
      payload: <String, dynamic>{'session_id': sessionId},
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Set the session mode (`acp.set_mode`) to [modeId].
  Future<Map<String, dynamic>> acpSetMode({
    required String sessionId,
    required String modeId,
  }) async {
    final reply = await _callOk(
      'acp.set_mode',
      payload: <String, dynamic>{
        'session_id': sessionId,
        'mode_id': modeId,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Set a session config option (`acp.set_config_option`). [value] is
  /// forwarded verbatim: a string is a value id, a bool is a toggle, and a
  /// map is accepted by the gateway as an explicit typed value object.
  Future<Map<String, dynamic>> acpSetConfigOption({
    required String sessionId,
    required String configId,
    required Object value,
  }) async {
    final reply = await _callOk(
      'acp.set_config_option',
      payload: <String, dynamic>{
        'session_id': sessionId,
        'config_id': configId,
        'value': value,
      },
    );
    final data = reply.data;
    return data is Map<String, dynamic>
        ? data
        : const <String, dynamic>{};
  }

  /// Explicit shutdown: no reconnect is scheduled.
  Future<void> disconnect() async {
    _wantsConnection = false;
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
    _authenticated = false;
    _failAuth(
      const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'Disconnected.',
      ),
    );
    _failAllPending(
      const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'Disconnected.',
      ),
    );
    await _teardownTransport();
    _settings = null;
    _emit(
      state: DaemonConnectionState.disconnected,
      clearCore: true,
      clearError: true,
      attempt: 0,
    );
  }

  Future<void> _teardownTransport() async {
    _stopHeartbeat();
    await _messageSub?.cancel();
    _messageSub = null;
    await _errorSub?.cancel();
    _errorSub = null;
    final transport = _transport;
    _transport = null;
    if (transport != null) await transport.close();
  }

  void dispose() {
    _wantsConnection = false;
    _eventSubscribers.clear();
    _topicRefCounts.clear();
    _pinnedTopics.clear();
    _presenceListeners.clear();
    _statusListeners.clear();
    _acpPermissionListeners.clear();
    _acpUpdateListeners.clear();
    _reconnectTimer?.cancel();
    _reconnectTimer = null;
    _failAllPending(
      const DaemonClientException(
        kind: DaemonFailureKind.notConnected,
        message: 'Client disposed.',
      ),
    );
    final transport = _transport;
    _teardownTransport().whenComplete(() => transport?.dispose());
    _status.close();
  }
}
