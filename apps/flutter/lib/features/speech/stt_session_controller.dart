// SPDX-License-Identifier: GPL-3.0-or-later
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
    SttSessionClient? client,
    MicInput? mic,
    VadGate? vadGate,
    void Function(SttSessionState state)? onStateChanged,
    void Function(SttTranscriptLine line)? onTranscript,
  }) : _client = client,
       _mic = mic,
       _gateSlot = vadGate ?? VadGate.disabled(),
       _onStateChanged = onStateChanged,
       _onTranscript = onTranscript;

  final SttSessionClient? _client;
  final void Function(SttSessionState)? _onStateChanged;
  final void Function(SttTranscriptLine)? _onTranscript;
  final MicInput? _mic;
  VadGate _gateSlot;
  VadGate get _vadGate => _gateSlot;

  /// Swap the VAD gate (chat glue applies the persisted hearing settings
  /// here before each dictation start). Resets any buffered frames so a
  /// settings change never leaks pre-roll across sessions.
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
    _unavailableReason = next == SttSessionState.unavailable
        ? _client?.unavailableReason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
    _onStateChanged?.call(next);
    if (next == SttSessionState.connected) {
      _startMic();
    }
    if (next == SttSessionState.unavailable || next == SttSessionState.closed) {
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
    await _cancelSubs();
    _stateSub = client.stateStream.listen(_emitState);
    _frameSub = client.frames.listen(_onFrame);
    try {
      final result = await client.connect(
        providerId: providerId,
        model: model,
        language: language,
      );
      if (result != _state) _emitState(result);
      return _state;
    } on Object {
      _emitState(SttSessionState.unavailable);
      return _state;
    }
  }

  /// Stop capture and close the session. Never throws.
  Future<void> stop() async {
    await _stopMic();
    try {
      await _client?.close();
    } on Object {
      // Fail-soft: local state still lands in closed below.
    }
    await _cancelSubs();
    _emitState(SttSessionState.closed);
  }

  /// Begin mic capture (once per connected transition). Chunks forward
  /// while connected; anything else is dropped.
  void _startMic() {
    final mic = _mic;
    if (mic == null || _micSub != null) return;
    _micSub = mic.start().listen(_onMicChunk);
  }

  void _onMicChunk(MicChunk chunk) {
    if (_state != SttSessionState.connected) return;
    final client = _client;
    if (client == null || chunk.pcm16Bytes.isEmpty) return;
    // VAD gate: silence is dropped before it costs a streaming send (and
    // cannot hallucinate transcripts). Disabled gates pass chunks through.
    for (final pass in _vadGate.filter(chunk)) {
      unawaited(
        client
            .sendChunk(pass.pcm16Bytes)
            .then((ok) {
              if (!ok) _emitState(SttSessionState.unavailable);
            })
            .onError((Object _, StackTrace _) {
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
    await _frameSub?.cancel();
    await _stateSub?.cancel();
    _frameSub = null;
    _stateSub = null;
    await _micSub?.cancel();
    _micSub = null;
  }

  /// Terminal: close session, cancel subs, close streams.
  Future<void> dispose() async {
    await stop();
    await _states.close();
    await _transcripts.close();
  }
}
