// SPDX-License-Identifier: MIT
//
// Flutter client leg of the daemon streaming-STT relay (STT Slice 4b).
// Wire shapes are SttSessionConnect/Send/Close + SttSessionFrameData in
// crates/anima-channel/src/wire.rs (landed f8ebc252). The daemon mints the
// session id on `stt_session.connect` and reads the Deepgram key from its
// own provider store; this client never sends a key or a session id. Audio
// crosses as base64 16 kHz mono s16le PCM (`audio` field) on
// `stt_session.send`; transcripts arrive on the `stt_session.frame` event
// topic as interim/final frames grouped by the daemon-minted sessionId.
//
// Mirrors live_session_client.dart (subscribe → connect → send → close,
// fail-soft unavailable with reason), with two shape-driven differences:
// the sessionId is parsed from the connect reply (daemon-minted, unlike
// live_session's client-minted id) and frames carry typed kind/text
// (interim|final|error) instead of a verbatim Bidi message.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'daemon_client.dart';

/// Streaming STT input sample rate (daemon contract: 16 kHz mono s16le PCM).
const int kSttSessionSampleRate = 16000;

/// Lifecycle of one [SttSessionClient] session.
enum SttSessionState { idle, connecting, connected, unavailable, closed }

/// Kind of one `stt_session.frame` transcript update (`SttSessionFrameKind`).
enum SttSessionFrameKind { interim, final_ }

/// One transcript frame relayed from the daemon (`SttSessionFrameData`).
class SttSessionFrame {
  const SttSessionFrame({
    required this.sessionId,
    required this.kind,
    required this.text,
    this.error,
    this.seq = 0,
    this.tsMs = 0,
  });

  /// Server-minted session id from `stt_session.connect`.
  final String sessionId;

  final SttSessionFrameKind kind;

  /// Transcript text (empty on error frames).
  final String text;

  /// Scrubbed terminal error message; present only on error frames.
  final String? error;

  /// Monotonic publication sequence stamped by the daemon bus.
  final int seq;

  /// Producer timestamp, unix epoch milliseconds stamped by the daemon bus.
  final int tsMs;

  bool get isInterim => kind == SttSessionFrameKind.interim;
  bool get isFinal => kind == SttSessionFrameKind.final_;
  bool get isError => error != null;
}

/// Thin fail-soft client over the daemon `stt_session.*` verbs.
///
/// Every public call resolves to a typed state/result instead of throwing
/// across the API boundary: a gated verb (`rpc_actions_disabled`), a
/// missing daemon-side Deepgram key, a timeout, or a dead socket all land
/// in [SttSessionState.unavailable] with [unavailableReason] set. No
/// credential is ever sent; optional [SttSessionConnectRequest] hints
/// (`providerId`/`model`/`language`) pass through verbatim and are
/// resolved daemon-side.
class SttSessionClient {
  SttSessionClient({required this._client});

  final DaemonClient _client;
  final StreamController<SttSessionFrame> _frames =
      StreamController<SttSessionFrame>.broadcast();
  final StreamController<SttSessionState> _states =
      StreamController<SttSessionState>.broadcast();

  SttSessionState _state = SttSessionState.idle;
  String? _sessionId;
  String? _unavailableReason;

  /// Resolved provider id echoed by `stt_session.connect` (non-secret).
  String? _providerId;

  /// Resolved model echoed by `stt_session.connect` (non-secret).
  String? _model;
  void Function()? _detachListener;

  /// Bumped synchronously by [connect] and [close]. Async continuations
  /// capture it on entry; a mismatch means Stop/restart superseded them,
  /// so they must not touch state, the listener, or the session id.
  int _generation = 0;

  /// Session id being closed by the in-flight [close]: frames for it keep
  /// flowing ([_onEvent] still forwards same-session finals) through the
  /// close RPC AND the following `event.unsubscribe` ack — the daemon
  /// writes the close reply, then drains lane events, so the queued
  /// final can land after the close reply but before the unsubscribe
  /// ack. Cleared with the listener only when close completes.
  String? _closingSessionId;

  /// Final (seq, text) pairs already forwarded during an in-flight
  /// [close]; the daemon can redeliver the queued final while draining
  /// after the close reply, and it must reach subscribers exactly
  /// once. Cleared when the close settles and on each new connect.
  final Set<(int, String)> _seenCloseFinals = <(int, String)>{};

  /// Transcript frames for the active session, filtered by sessionId.
  Stream<SttSessionFrame> get frames => _frames.stream;

  /// Broadcast state transitions (connecting/connected/unavailable/closed).
  Stream<SttSessionState> get stateStream => _states.stream;

  SttSessionState get state => _state;

  /// Active server-minted session id, or null when no session is open.
  String? get sessionId => _sessionId;

  /// Why the session became [SttSessionState.unavailable], when it did.
  String? get unavailableReason => _unavailableReason;

  /// Resolved provider id from the connect reply, when known.
  String? get providerId => _providerId;

  /// Resolved model from the connect reply, when known.
  String? get model => _model;

  bool get _isActive =>
      _state == SttSessionState.connecting ||
      _state == SttSessionState.connected;

  void _transition(SttSessionState next, [String? reason]) {
    _state = next;
    _unavailableReason = next == SttSessionState.unavailable
        ? reason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
  }

  /// Opens one streaming session: subscribes to `stt_session.frame`, then
  /// issues `stt_session.connect` with the optional resolution hints and
  /// parses the daemon-minted `sessionId` (plus resolved `providerId` /
  /// `model`) from the reply. No credential and no client-chosen session
  /// id is ever sent.
  ///
  /// Resolves to the resulting state; never throws.
  Future<SttSessionState> connect({
    String? providerId,
    String? model,
    String? language,
  }) async {
    if (_isActive) return _state;
    final gen = ++_generation;
    _seenCloseFinals.clear();

    _transition(SttSessionState.connecting);

    // Register before subscribing so no early frame can race past us.
    // Drop any listener orphaned by a superseded connect first, so the
    // replacement never inherits a second subscription.
    _detach();
    _detachListener = _client.onEvent(_onEvent);

    try {
      final subscribe = await _client.call(
        'event.subscribe',
        payload: <String, dynamic>{
          'topics': <String>[EventTopic.sttSessionFrame.wireName],
        },
      );
      if (gen != _generation) return _state;
      if (!subscribe.ok) {
        return _markUnavailable(
          subscribe.error?.message ?? 'event.subscribe failed.',
          gen,
        );
      }

      final reply = await _client.call(
        'stt_session.connect',
        payload: <String, dynamic>{
          if (providerId != null && providerId.isNotEmpty)
            'providerId': providerId,
          if (model != null && model.isNotEmpty) 'model': model,
          if (language != null && language.isNotEmpty) 'language': language,
        },
      );
      // Parse the minted id once for a successful reply; the superseded
      // branch below releases it in isolation, the current-generation
      // branch adopts it. No await intervenes before the gen check.
      final data = reply.data;
      final mintedId = data is Map<String, dynamic> ? data['sessionId'] : null;
      final mintedSessionId = reply.ok && mintedId is String && mintedId.isNotEmpty
          ? mintedId
          : null;
      if (gen != _generation) {
        // Superseded while connecting: release any minted daemon session
        // without touching the replacement's state, session id, or listener.
        if (mintedSessionId != null) {
          await _releaseSession(mintedSessionId);
        }
        return _state;
      }
      if (!reply.ok) {
        return _markUnavailable(
          reply.error?.message ?? 'stt_session.connect failed.',
          gen,
        );
      }

      if (mintedSessionId == null) {
        return _markUnavailable(
          'stt_session.connect reply missing sessionId.',
          gen,
        );
      }
      _sessionId = mintedSessionId;
      if (data is Map<String, dynamic>) {
        final resolvedProvider = data['providerId'];
        if (resolvedProvider is String && resolvedProvider.isNotEmpty) {
          _providerId = resolvedProvider;
        }
        final resolvedModel = data['model'];
        if (resolvedModel is String && resolvedModel.isNotEmpty) {
          _model = resolvedModel;
        }
      }
    } on DaemonClientException catch (e) {
      if (gen != _generation) return _state;
      return _markUnavailable(e.message, gen);
    } on Object catch (e) {
      if (gen != _generation) return _state;
      return _markUnavailable('$e', gen);
    }

    if (gen != _generation) return _state;
    _transition(SttSessionState.connected);
    return _state;
  }

  /// Forwards one base64-encoded PCM16 chunk via `stt_session.send`.
  /// Returns false without throwing when no session is active, the chunk
  /// is empty, or the RPC fails (the session then transitions to
  /// unavailable, since the daemon-side stream is gone).
  Future<bool> sendChunk(Uint8List pcm16Bytes) =>
      sendAudio(base64Encode(pcm16Bytes));

  /// Forwards one already-base64-encoded `audio` chunk via
  /// `stt_session.send` (daemon caps decoded length at 64 KiB).
  Future<bool> sendAudio(String audio) async {
    final id = _sessionId;
    if (_state != SttSessionState.connected ||
        id == null ||
        id == _closingSessionId) {
      return false;
    }
    if (audio.trim().isEmpty) return false;
    final gen = _generation;

    try {
      final reply = await _client.call(
        'stt_session.send',
        payload: <String, dynamic>{'sessionId': id, 'audio': audio},
      );
      // Close/restart superseded this send: never flip the replacement
      // session to unavailable for a dead generation's late result.
      if (gen != _generation) return false;
      if (!reply.ok) {
        _markUnavailable(reply.error?.message ?? 'stt_session.send failed.');
        return false;
      }
      return true;
    } on DaemonClientException catch (e) {
      if (gen != _generation) return false;
      _markUnavailable(e.message);
      return false;
    } on Object catch (e) {
      if (gen != _generation) return false;
      _markUnavailable('$e');
      return false;
    }
  }

  /// Tears the session down: `stt_session.close` (idempotent daemon-side),
  /// best-effort `event.unsubscribe`, then local detach. Never throws; a
  /// failed close RPC still ends in [SttSessionState.closed] locally.
  /// Streams stay open so the client can connect again afterwards.
  Future<void> close() async {
    // Invalidate any in-flight connect/send synchronously, before the
    // first await, so a late result sees a stale generation and no new
    // audio is sent. The listener and session id STAY until the close
    // RPC completes, so a same-session final arriving during the await
    // still forwards; detach/clear happen only if this close is still
    // the generation owner when it finishes.
    final gen = ++_generation;
    final id = _sessionId;
    var hasSession = false;
    if (id != null && _state != SttSessionState.closed) {
      hasSession = true;
      _closingSessionId = id;
      await _releaseSession(id);
      if (gen != _generation) return;
      try {
        await _client.call(
          'event.unsubscribe',
          payload: <String, dynamic>{
            'topics': <String>[EventTopic.sttSessionFrame.wireName],
          },
        );
      } on Object {
        // A dead socket cannot unsubscribe; local detach is authoritative.
      }
      if (gen != _generation) return;
    }
    // One generation-checked cleanup: reached synchronously when there
    // is no session to close (unchanged timing), or after the remote
    // close + unsubscribe when there is. The id guard preserves the
    // remote-close branch's replacement protection; the no-session
    // branch cleared unconditionally.
    _detach();
    if (!hasSession || _sessionId == id) _sessionId = null;
    _closingSessionId = null;
    _seenCloseFinals.clear();
    if (gen != _generation) return;
    _transition(SttSessionState.closed);
  }

  /// Best-effort `stt_session.close` for one daemon id. Never throws and
  /// never touches local state, so a superseded connect can release its
  /// minted session without disturbing the replacement.
  Future<void> _releaseSession(String id) async {
    try {
      await _client.call(
        'stt_session.close',
        payload: <String, dynamic>{'sessionId': id},
      );
    } on Object {
      // Best-effort: close is idempotent daemon-side.
    }
  }

  /// [close] plus closes the broadcast streams. Terminal for this instance.
  Future<void> dispose() async {
    await close();
    await _frames.close();
    await _states.close();
  }

  SttSessionState _markUnavailable(String reason, [int? gen]) {
    // A stale generation must not detach the replacement's listener or
    // clear its session id.
    if (gen != null && gen != _generation) return _state;
    _detach();
    _sessionId = null;
    _transition(SttSessionState.unavailable, reason);
    return _state;
  }

  void _detach() {
    _detachListener?.call();
    _detachListener = null;
  }

  void _onEvent(GatewayEventFrame event) {
    // Total parser: never throw into the daemon dispatch loop.
    try {
      if (event.topic != EventTopic.sttSessionFrame) return;
      final id = _sessionId;
      if (id == null) return;

      final rawSessionId = event.data['sessionId'];
      if (rawSessionId != id) return;

      final rawKind = event.data['kind'];
      final rawText = event.data['text'];
      final rawError = event.data['error'];
      final SttSessionFrameKind kind;
      final String errorText;
      switch (rawKind) {
        case 'interim':
          kind = SttSessionFrameKind.interim;
          errorText = '';
        case 'final':
          kind = SttSessionFrameKind.final_;
          errorText = '';
        case 'error':
          // Error frames carry an empty `text` and the scrubbed message in
          // `error`; surface them on the final channel so consumers see one
          // terminal shape that also reads as an error.
          kind = SttSessionFrameKind.final_;
          errorText = rawError is String && rawError.isNotEmpty
              ? rawError
              : 'stt_session error';
        default:
          return;
      }

      final rawSeq = event.data['seq'];
      final rawTsMs = event.data['ts_ms'];
      final seq = rawSeq is num ? rawSeq.toInt() : 0;
      // During an in-flight close the daemon may redeliver the queued
      // final (lane drain after the close reply): forward it exactly
      // once.
      if (_closingSessionId == id &&
          kind == SttSessionFrameKind.final_ &&
          errorText.isEmpty &&
          !_seenCloseFinals.add((seq, rawText is String ? rawText : ''))) {
        return;
      }
      final frame = SttSessionFrame(
        sessionId: id,
        kind: kind,
        text: rawText is String ? rawText : '',
        error: rawKind == 'error' ? errorText : null,
        seq: rawSeq is num ? rawSeq.toInt() : 0,
        tsMs: rawTsMs is num ? rawTsMs.toInt() : 0,
      );
      if (!_frames.isClosed) _frames.add(frame);
    } on Object {
      // Malformed frame: skip, never break the shared dispatch loop.
    }
  }
}
