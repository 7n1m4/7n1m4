// SPDX-License-Identifier: MIT
//
// Live-transcribe controller for the playground: owns one
// [SttSessionClient] lifecycle, forwards microphone chunks (16 kHz PCM16)
// to the daemon while connected, and accumulates interim/final transcript
// frames for the UI. Round-9 mic pattern mirrored from
// [LiveSessionController]: capture starts only on the connected transition,
// permission denial surfaces via [micUnavailableReason] with no fake
// capture, and every public call is fail-soft.
//
// Wire reference: SttSession* in crates/anima-channel/src/wire.rs.

import 'dart:async';

import '../../daemon_client/stt_session_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/record_mic_input.dart';
import 'vad_gate.dart';

/// What a transcript frame means to the live-transcribe section.
enum SttTranscriptKind { interim, finalLine, error }

/// One transcript line surfaced to the UI.
class SttTranscriptLine {
  const SttTranscriptLine({required this.kind, required this.text});

  final SttTranscriptKind kind;
  final String text;
}

/// Owns the live-transcribe session for the playground section.
///
/// Subscriptions are started on [start] and cancelled on [stop]/[dispose].
/// When a [MicInput] is injected, [start] also begins capture once the
/// client is connected: chunks are forwarded via
/// [SttSessionClient.sendChunk] while connected. A null mic keeps the
/// session frame-only (useful in tests that do not model capture).
class SttSessionController {
  SttSessionController({
    this._client,
    this._mic,
    VadGate? vadGate,
    this._onStateChanged,
    this._onTranscript,
  }) : _gateSlot = vadGate ?? VadGate.disabled();

  final SttSessionClient? _client;
  final void Function(SttSessionState)? _onStateChanged;
  final void Function(SttTranscriptLine)? _onTranscript;
  final MicInput? _mic;
  VadGate _gateSlot;
  VadGate get _vadGate => _gateSlot;

  /// Refresh the gate before each dictation or live-transcribe start.
  /// If hearing settings are unavailable, pass audio through unfiltered.
  Future<void> applyVadSettings(
    Future<Map<String, dynamic>> Function(String) readSettings,
  ) async {
    try {
      final hearing = await readSettings('hearing');
      setVadGate(VadGate.fromSettings(hearing));
    } on Object {
      setVadGate(VadGate.disabled());
    }
  }

  /// Reset buffered frames so pre-roll never leaks across sessions.
  void setVadGate(VadGate gate) {
    _gateSlot = gate;
    _gateSlot.reset();
  }

  final StreamController<SttSessionState> _states =
      StreamController<SttSessionState>.broadcast();
  final StreamController<SttTranscriptLine> _transcripts =
      StreamController<SttTranscriptLine>.broadcast();

  StreamSubscription<SttSessionFrame>? _frameSub;
  StreamSubscription<SttSessionState>? _stateSub;
  StreamSubscription<MicChunk>? _micSub;

  SttSessionState _state = SttSessionState.idle;
  String? _unavailableReason;
  String? _interimText = '';

  /// Bumped synchronously by [start] and [stop]. Late connect/send
  /// continuations from a superseded generation must not emit state,
  /// forward transcripts, or start the mic.
  int _generation = 0;

  /// True from the synchronous entry of [stop] until teardown finishes (or a
  /// new [start] supersedes it). Blocks outgoing `stt_session.send` frames
  /// across the closing boundary.
  bool _closing = false;

  SttSessionState get state => _state;
  String? get unavailableReason => _unavailableReason;

  /// Latest provisional transcript from the active session.
  String? get interimText => _interimText;

  /// Why the mic is unavailable (permission denied / plugin error), when the
  /// injected capture reported a reason.
  String? get micUnavailableReason => _mic is MicReasonProbe
      ? (_mic as MicReasonProbe).micUnavailableReason
      : null;

  /// Whether microphone capture is currently running.
  bool get micActive => _micSub != null;

  Stream<SttSessionState> get stateStream => _states.stream;
  Stream<SttTranscriptLine> get transcripts => _transcripts.stream;

  void _emitState(SttSessionState next) {
    _state = next;
    final ended = next == SttSessionState.unavailable ||
        next == SttSessionState.closed;
    if (ended) _interimText = '';
    _unavailableReason = next == SttSessionState.unavailable
        ? _client?.unavailableReason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
    _onStateChanged?.call(next);
    if (next == SttSessionState.connected) {
      _startMic();
    }
    if (ended) {
      unawaited(_stopMic());
    }
  }

  /// Connect (or no-op when already connected/connecting). Never throws.
  Future<SttSessionState> start({
    String? providerId,
    String? model,
    String? language,
  }) async {
    final client = _client;
    if (client == null) {
      _emitState(SttSessionState.unavailable);
      return _state;
    }
    if (_state == SttSessionState.connected ||
        _state == SttSessionState.connecting) {
      return _state;
    }
    final gen = ++_generation;
    _closing = false;
    await _cancelSubs();
    if (gen != _generation) return _state;
    _interimText = '';
    _stateSub = client.stateStream.listen(_emitState);
    _frameSub = client.frames.listen(_onFrame);
    try {
      final result = await client.connect(
        providerId: providerId,
        model: model,
        language: language,
      );
      if (gen != _generation) return _state;
      if (result != _state) _emitState(result);
      return _state;
    } on Object {
      if (gen != _generation) return _state;
      final stateSub = _stateSub;
      final frameSub = _frameSub;
      _stateSub = null;
      _frameSub = null;
      final stateCancel = stateSub?.cancel();
      final frameCancel = frameSub?.cancel();
      try {
        await stateCancel;
      } on Object {
        // Fail-soft: start() must never throw.
      }
      try {
        await frameCancel;
      } on Object {
        // Fail-soft: start() must never throw.
      }
      if (gen != _generation) return _state;
      _emitState(SttSessionState.unavailable);
      return _state;
    }
  }

  /// Stop capture and close the session. Never throws.
  Future<void> stop() async {
    // Invalidate synchronously, before the first await, so late
    // connect/send continuations cannot resurrect this generation and
    // no new mic chunk forwards. Mic stop is still AWAITED (capture the
    // current sub first): an unawaited physical stop could land on the
    // next session's capture. Frame/state subs stay until the client
    // close completes, so a same-session final arriving during the
    // close RPC still reaches [_onFrame]; they are cancelled after.
    final gen = ++_generation;
    _closing = true;
    final micWasActive = _micSub != null;
    try {
      await _stopMic();
    } on Object {
      // Fail-soft: capture is considered stopped.
    }
    try {
      await _client?.close();
    } on Object {
      // Fail-soft: local state still lands in closed below.
    }
    if (gen != _generation) return;
    await _cancelSubs();
    if (gen != _generation) return;
    // A restart that slipped in while awaiting owns `_micSub` now; only
    // the state landing is ours to skip (handled by the gen checks).
    if (micWasActive && _micSub != null) {
      _closing = false;
      return;
    }
    _closing = false;
    _emitState(SttSessionState.closed);
  }

  /// Begin mic capture (once per connected transition). Chunks forward
  /// while connected; anything else is dropped.
  void _startMic() {
    final mic = _mic;
    if (mic == null || _micSub != null) return;
    final micGen = _generation;
    _micSub = mic.start().listen((chunk) => _onMicChunk(chunk, micGen));
  }

  void _onMicChunk(MicChunk chunk, int micGen) {
    if (_closing ||
        micGen != _generation ||
        _state != SttSessionState.connected) {
      return;
    }
    final client = _client;
    if (client == null || chunk.pcm16Bytes.isEmpty) return;
    // VAD gate: silence is dropped before it costs a streaming send (and
    // cannot hallucinate transcripts). Disabled gates pass chunks through.
    for (final pass in _vadGate.filter(chunk)) {
      if (_closing ||
          micGen != _generation ||
          _state != SttSessionState.connected) {
        break;
      }
      unawaited(
        client
            .sendChunk(pass.pcm16Bytes)
            .then((ok) {
              if (micGen != _generation || ok) return;
              _emitState(SttSessionState.unavailable);
            })
            .onError((Object _, StackTrace _) {
              if (micGen != _generation) return;
              _emitState(SttSessionState.unavailable);
            }),
      );
    }
  }

  Future<void> _stopMic() async {
    final sub = _micSub;
    _micSub = null;
    await sub?.cancel();
    try {
      await _mic?.stop();
    } on Object {
      // Fail-soft: capture is considered stopped.
    }
  }

  void _onFrame(SttSessionFrame frame) {
    // Frames never forward after close completes (state closed) or after
    // the session went unavailable. During an in-flight [stop] the state
    // is still connected/connecting, so a same-session final arriving
    // while the close RPC is awaited is retained exactly once; frames
    // injected after close finishes (or for a superseded session, which
    // the client filters by sessionId) are dropped at the client and,
    // after restart, by the fresh subscription's session filter.
    if (_state == SttSessionState.closed ||
        _state == SttSessionState.unavailable) {
      return;
    }
    if (frame.isError) {
      _addTranscript(
        SttTranscriptLine(
          kind: SttTranscriptKind.error,
          text: frame.error ?? frame.text,
        ),
      );
      return;
    }
    if (frame.isInterim) {
      _interimText = frame.text;
      _addTranscript(
        SttTranscriptLine(kind: SttTranscriptKind.interim, text: frame.text),
      );
      return;
    }
    // Final: the segment under revision is committed; a trailing empty
    // final just clears the interim line.
    _interimText = '';
    if (frame.text.isNotEmpty) {
      _addTranscript(
        SttTranscriptLine(kind: SttTranscriptKind.finalLine, text: frame.text),
      );
    }
  }

  void _addTranscript(SttTranscriptLine line) {
    if (!_transcripts.isClosed) _transcripts.add(line);
    _onTranscript?.call(line);
  }

  Future<void> _cancelSubs() async {
    // Capture-then-cancel: a superseded stop()/start() awaiting an RPC
    // must never cancel subscriptions a restart installed meanwhile.
    final frameSub = _frameSub;
    final stateSub = _stateSub;
    final micSub = _micSub;
    _frameSub = null;
    _stateSub = null;
    _micSub = null;
    await frameSub?.cancel();
    await stateSub?.cancel();
    await micSub?.cancel();
  }

  /// Terminal: close session, cancel subs, close streams.
  Future<void> dispose() async {
    await stop();
    await _states.close();
    await _transcripts.close();
  }
}
