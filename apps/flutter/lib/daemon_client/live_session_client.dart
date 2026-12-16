// SPDX-License-Identifier: MIT
//
// Flutter client leg of the daemon Gemini Live Bidi relay (T-final T3-6,
// leg-3). Protocol reference (deleted web-death C3, `f40c2d277`):
// packages/stage-ui/src/stores/modules/live-session.ts
// (`startViaDaemon` / `handleLiveFrame` / `sendLiveMessage`) and
// buildLiveSetupMessage in gemini-live-seams.ts;
// wire shapes are LiveSessionConnect/Send/Close + LiveSessionFrameData in
// crates/anima-channel/src/wire.rs. The daemon holds the Google key and
// forwards Bidi frames verbatim; this client never sends or receives a key.
//
// Integration depth is deliberately client-only: Flutter has no live-session
// feature surface and no real microphone capture yet (speech/mic_input.dart
// is a Noop seam), so nothing calls this client from the UI today. Upstream
// frames surface on [LiveSessionRelayClient.frames]; decoded inlineData PCM
// surfaces on [LiveSessionRelayClient.pcmChunks] for the future gapless
// playback wiring. (speech/pcm_player.dart stops the previous utterance on
// every play(), which would clip streamed chunks, so playback is NOT routed
// through it here — that stays a queued follow-up, not a new audio engine.)

import 'dart:async';
import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'daemon_client.dart';

/// Gemini Live model used by the TS client (gemini-live-seams.ts).
const String kGeminiLiveModel = 'models/gemini-3.1-flash-live-preview';

/// Gemini Live PCM16 output sample rate (gemini-live-seams.ts).
const int kGeminiLiveSampleRate = 24000;

/// Lifecycle of one [LiveSessionRelayClient] session.
enum LiveSessionState { idle, connecting, connected, unavailable, closed }

/// One upstream Bidi frame relayed from the daemon (`LiveSessionFrameData`).
class LiveSessionFrame {
  const LiveSessionFrame({
    required this.sessionId,
    required this.message,
    this.seq = 0,
    this.tsMs = 0,
  });

  /// Relay session id from `live_session.connect`.
  final String sessionId;

  /// Upstream Bidi frame, verbatim JSON text.
  final String message;

  /// Monotonic publication sequence stamped by the daemon bus.
  final int seq;

  /// Producer timestamp, unix epoch milliseconds stamped by the daemon bus.
  final int tsMs;
}

/// One decoded `inlineData` PCM16 audio chunk from an upstream frame.
class LivePcmChunk {
  const LivePcmChunk({required this.bytes, required this.sampleRate});

  /// Interleaved signed 16-bit little-endian PCM.
  final Uint8List bytes;

  /// Sample rate in Hz (24 kHz unless the mime type says otherwise).
  final int sampleRate;
}

/// Builds the Bidi `setup` message forwarded verbatim by the daemon on
/// `live_session.connect`. Dart mirror of TS `buildLiveSetupMessage`
/// (gemini-live-seams.ts): the AUDIO response modality is mandatory for
/// Bidi session stability, so it is not optional here.
///
/// [functionDeclarations] are pre-mapped Gemini function declarations; the
/// AIRI-tool-to-Gemini mapping stays with the TS/tool-registry owners and
/// Flutter has no tool registry to map from yet.
Map<String, dynamic> buildLiveSetupMessage({
  String? model,
  String? voiceName,
  String? systemPrompt,
  List<Map<String, dynamic>>? functionDeclarations,
  bool isGroundingEnabled = false,
}) {
  final tools = <Map<String, dynamic>>[];
  if (functionDeclarations != null && functionDeclarations.isNotEmpty) {
    tools.add(<String, dynamic>{'functionDeclarations': functionDeclarations});
  }
  if (isGroundingEnabled) {
    tools.add(<String, dynamic>{'google_search': <String, dynamic>{}});
  }

  return <String, dynamic>{
    'setup': <String, dynamic>{
      'model': model ?? kGeminiLiveModel,
      'generationConfig': <String, dynamic>{
        // NOTICE: responseModalities MUST ALWAYS contain 'AUDIO' (TS seam).
        'responseModalities': <String>['AUDIO'],
        'speechConfig': <String, dynamic>{
          'voiceConfig': <String, dynamic>{
            'prebuiltVoiceConfig': <String, dynamic>{
              'voiceName': voiceName ?? 'Puck',
            },
          },
        },
      },
      if (tools.isNotEmpty) 'tools': tools,
      'historyConfig': <String, dynamic>{'initialHistoryInClientContent': true},
      'systemInstruction': <String, dynamic>{
        'parts': <Map<String, dynamic>>[
          <String, dynamic>{'text': systemPrompt ?? 'You are an AI assistant.'},
        ],
      },
    },
  };
}

/// Thin fail-soft client over the daemon `live_session.*` relay verbs.
///
/// Every public call resolves to a typed state/result instead of throwing
/// across the API boundary: a gated verb (`rpc_actions_disabled`), a
/// missing daemon-side Google key, a timeout, or a dead socket all land in
/// [LiveSessionState.unavailable] with [unavailableReason] set, mirroring
/// the TS client's `error.value = 'Live session unavailable: ...'` path.
class LiveSessionRelayClient {
  LiveSessionRelayClient({required this._client}) {
    _frames = StreamController<LiveSessionFrame>.broadcast(
      onListen: _flushEarlyFrames,
    );
    _pcmChunks = StreamController<LivePcmChunk>.broadcast(
      onListen: _flushEarlyPcmChunks,
    );
  }

  static const int _maxEarlyFrames = 128;

  final DaemonClient _client;
  final Random _random = Random.secure();
  late final StreamController<LiveSessionFrame> _frames;
  late final StreamController<LivePcmChunk> _pcmChunks;
  final StreamController<LiveSessionState> _states =
      StreamController<LiveSessionState>.broadcast();

  final List<LiveSessionFrame> _earlyFrames = <LiveSessionFrame>[];
  final List<LivePcmChunk> _earlyPcmChunks = <LivePcmChunk>[];

  LiveSessionState _state = LiveSessionState.idle;
  String? _sessionId;
  String? _unavailableReason;
  void Function()? _detachListener;
  int _mintCounter = 0;
  int _generation = 0;

  /// Upstream Bidi frames for the active session, filtered by sessionId.
  Stream<LiveSessionFrame> get frames => _frames.stream;

  /// Decoded `inlineData` audio/pcm chunks from upstream frames, in order.
  Stream<LivePcmChunk> get pcmChunks => _pcmChunks.stream;

  /// Broadcast state transitions (connecting/connected/unavailable/closed).
  Stream<LiveSessionState> get stateStream => _states.stream;

  LiveSessionState get state => _state;

  /// Active relay session id, or null when no session is open.
  String? get sessionId => _sessionId;

  /// Why the session became [LiveSessionState.unavailable], when it did.
  String? get unavailableReason => _unavailableReason;

  bool get _isActive =>
      _state == LiveSessionState.connecting ||
      _state == LiveSessionState.connected;

  void _transition(LiveSessionState next, [String? reason]) {
    _state = next;
    _unavailableReason = next == LiveSessionState.unavailable
        ? reason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
  }

  String _mintSessionId() {
    final stamp = DateTime.now().microsecondsSinceEpoch.toRadixString(16);
    final entropy = _random.nextInt(1 << 32).toRadixString(16);
    return 'live-$stamp-${_mintCounter++}-$entropy';
  }

  /// Opens one relay session: subscribes to `live_session.frame`, then
  /// issues `live_session.connect` with a client-minted [sessionId] (fresh
  /// per call unless injected) and the verbatim Bidi [setup] object. No
  /// credential is ever sent; the daemon reads its own provider key.
  ///
  /// Resolves to the resulting state; never throws.
  Future<LiveSessionState> connect({
    Map<String, dynamic>? setup,
    String? sessionId,
  }) async {
    if (_isActive) return _state;

    final generation = ++_generation;
    final id = sessionId ?? _mintSessionId();
    _sessionId = id;
    _clearEarlyBuffers();
    _transition(LiveSessionState.connecting);

    // Register before subscribing so no early frame can race past us; frames
    // arriving while live_session.connect is still in flight are buffered and
    // either flushed on connect success or rolled back cleanly on failure.
    _detach();
    _detachListener = _client.onEvent(_onEvent);

    try {
      final subscribe = await _client.call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>[EventTopic.liveSessionFrame.wireName],
        },
      );
      if (generation != _generation) return LiveSessionState.closed;
      if (!subscribe.ok) {
        return _markUnavailable(
          subscribe.error?.message ?? 'event.subscribe failed.',
        );
      }

      final reply = await _client.call(
        'live_session.connect',
        payload: <String, dynamic>{
          'sessionId': id,
          if (setup != null) 'setup': setup,
        },
      );
      if (generation != _generation) {
        // Close may have reached the daemon before this session existed.
        // Only retire the old id, leaving the shared frame topic alone.
        if (reply.ok && _sessionId != id) await _closeSession(id);
        return LiveSessionState.closed;
      }
      if (!reply.ok) {
        return _markUnavailable(
          reply.error?.message ?? 'live_session.connect failed.',
        );
      }
    } on Object catch (e) {
      if (generation != _generation) return LiveSessionState.closed;
      return _markUnavailable(e is DaemonClientException ? e.message : '$e');
    }

    _transition(LiveSessionState.connected);
    _flushEarlyFrames();
    _flushEarlyPcmChunks();
    return _state;
  }

  /// Forwards one Bidi [message] (raw JSON text) verbatim via
  /// `live_session.send`. Returns false without throwing when no session
  /// is active, the message is blank, or the RPC fails (the session then
  /// transitions to unavailable, since the daemon-side relay is gone).
  Future<bool> send(String message) async {
    final id = _sessionId;
    if (_state != LiveSessionState.connected || id == null) return false;
    if (message.trim().isEmpty) return false;
    final generation = _generation;

    try {
      final reply = await _client.call(
        'live_session.send',
        payload: <String, dynamic>{'sessionId': id, 'message': message},
      );
      if (generation != _generation) return false;
      if (!reply.ok) {
        _markUnavailable(reply.error?.message ?? 'live_session.send failed.');
        return false;
      }
      return true;
    } on Object catch (e) {
      if (generation == _generation) {
        _markUnavailable(e is DaemonClientException ? e.message : '$e');
      }
      return false;
    }
  }

  Future<void> _closeSession(String id) async {
    try {
      await _client.call(
        'live_session.close',
        payload: <String, dynamic>{'sessionId': id},
      );
    } on Object {
      // The session may already be gone or the socket disconnected.
    }
  }

  /// Detach synchronously so a new session can start during remote cleanup.
  Future<void> close() async {
    if (_state == LiveSessionState.closed) return;
    final generation = ++_generation;
    final id = _sessionId;
    _detach();
    _clearEarlyBuffers();
    _sessionId = null;
    _transition(LiveSessionState.closed);
    if (id == null) return;
    await _closeSession(id);
    if (generation != _generation) return;
    try {
      await _client.call(
        'event.unsubscribe',
        payload: <String, dynamic>{
          'topics': <String>[EventTopic.liveSessionFrame.wireName],
        },
      );
    } on Object {
      // A dead socket cannot unsubscribe. Local detach is authoritative.
    }
  }

  /// [close] plus closes the broadcast streams. Terminal for this instance.
  Future<void> dispose() async {
    await close();
    await _frames.close();
    await _pcmChunks.close();
    await _states.close();
  }

  LiveSessionState _markUnavailable(String reason) {
    ++_generation;
    _detach();
    _clearEarlyBuffers();
    _sessionId = null;
    _transition(LiveSessionState.unavailable, reason);
    return _state;
  }

  void _detach() {
    _detachListener?.call();
    _detachListener = null;
  }

  void _clearEarlyBuffers() {
    _earlyFrames.clear();
    _earlyPcmChunks.clear();
  }

  void _flushEarlyFrames() {
    if (_state != LiveSessionState.connected ||
        _frames.isClosed ||
        !_frames.hasListener ||
        _earlyFrames.isEmpty) {
      return;
    }
    final pending = List<LiveSessionFrame>.of(_earlyFrames);
    _earlyFrames.clear();
    for (final frame in pending) {
      if (_frames.isClosed) break;
      _frames.add(frame);
    }
  }

  void _flushEarlyPcmChunks() {
    if (_state != LiveSessionState.connected ||
        _pcmChunks.isClosed ||
        !_pcmChunks.hasListener ||
        _earlyPcmChunks.isEmpty) {
      return;
    }
    final pending = List<LivePcmChunk>.of(_earlyPcmChunks);
    _earlyPcmChunks.clear();
    for (final chunk in pending) {
      if (_pcmChunks.isClosed) break;
      _pcmChunks.add(chunk);
    }
  }

  void _onEvent(GatewayEventFrame event) {
    if (event.topic != EventTopic.liveSessionFrame) return;
    final id = _sessionId;
    if (id == null) return;

    final rawSessionId = event.data['sessionId'];
    final rawMessage = event.data['message'];
    if (rawSessionId != id || rawMessage is! String) return;

    final rawSeq = event.data['seq'];
    final rawTsMs = event.data['ts_ms'];
    final frame = LiveSessionFrame(
      sessionId: id,
      message: rawMessage,
      seq: rawSeq is num ? rawSeq.toInt() : 0,
      tsMs: rawTsMs is num ? rawTsMs.toInt() : 0,
    );
    if (_state == LiveSessionState.connecting) {
      // Hold frames emitted before live_session.connect settles so they are
      // delivered once connected (even if listeners attach right after
      // connect) and discarded cleanly if connect fails.
      if (_earlyFrames.length < _maxEarlyFrames) {
        _earlyFrames.add(frame);
        _collectPcmChunks(rawMessage, _earlyPcmChunks.add);
      }
      return;
    }
    _flushEarlyFrames();
    if (!_frames.isClosed) _frames.add(frame);
    _flushEarlyPcmChunks();
    _emitPcmChunks(rawMessage);
  }

  /// Decodes `serverContent.modelTurn.parts[].inlineData` audio/pcm chunks
  /// (the shape TS `handleLiveFrame` plays via `playPcmChunk`) onto
  /// [pcmChunks]. Malformed frames or chunks are skipped, never thrown.
  void _emitPcmChunks(String message) {
    _collectPcmChunks(message, (chunk) {
      if (!_pcmChunks.isClosed) _pcmChunks.add(chunk);
    });
  }

  void _collectPcmChunks(
    String message,
    void Function(LivePcmChunk chunk) onChunk,
  ) {
    Object? decoded;
    try {
      decoded = jsonDecode(message);
    } on Object {
      return;
    }
    if (decoded is! Map<String, dynamic>) return;
    final serverContent = decoded['serverContent'];
    if (serverContent is! Map<String, dynamic>) return;
    final modelTurn = serverContent['modelTurn'];
    if (modelTurn is! Map<String, dynamic>) return;
    final parts = modelTurn['parts'];
    if (parts is! List) return;

    for (final part in parts) {
      if (part is! Map<String, dynamic>) continue;
      final inlineData = part['inlineData'];
      if (inlineData is! Map<String, dynamic>) continue;
      final mimeType = inlineData['mimeType'];
      final data = inlineData['data'];
      if (mimeType is! String || !mimeType.startsWith('audio/pcm')) continue;
      if (data is! String || data.isEmpty) continue;

      final Uint8List bytes;
      try {
        bytes = base64Decode(data);
      } on Object {
        continue;
      }
      if (bytes.isEmpty) continue;
      onChunk(LivePcmChunk(bytes: bytes, sampleRate: _rateFromMime(mimeType)));
    }
  }

  static int _rateFromMime(String mimeType) {
    final match = RegExp(r'rate=(\d+)').firstMatch(mimeType);
    final rate = match == null ? null : int.tryParse(match.group(1)!);
    return rate != null && rate > 0 ? rate : kGeminiLiveSampleRate;
  }
}
