// SPDX-License-Identifier: GPL-3.0-or-later
//
// Live relay controller: owns one [LiveSessionRelayClient] lifecycle, routes
// decoded PCM chunks to the queue-mode [PcmPlayer], parses transcript/
// turnComplete from raw frames, and (slice B) forwards microphone chunks
// through [buildAudioPayload] to the relay while connected.
// TS reference (deleted web-death C3, `f40c2d277`):
// packages/stage-ui/src/stores/modules/live-session.ts
// (handleLiveFrame :382-560, sendText :870-907, sendRealtimeAudio :909-932,
// sendAudioStreamEnd :934-948).
//
// Every public call is fail-soft: nothing throws to the UI. Unavailable /
// closed / errors land in [state]/[unavailableReason] instead.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import '../../daemon_client/live_session_client.dart';
import '../../speech/mic_input.dart';
import '../../speech/pcm_player.dart';
import '../../speech/record_mic_input.dart';

/// One transcript line surfaced to the UI.
class LiveTranscriptLine {
  const LiveTranscriptLine({required this.role, required this.text});

  /// 'user' for inputTranscription, 'assistant' for outputTranscription.
  final String role;
  final String text;
}

/// Text send payload (TS live-session.ts:877-883).
Map<String, dynamic> buildTextPayload(String text) => <String, dynamic>{
  'realtimeInput': <String, dynamic>{'text': text},
};

/// Audio send payload (TS :920-927): 16 kHz base64 PCM.
Map<String, dynamic> buildAudioPayload(Uint8List pcm16Bytes) =>
    <String, dynamic>{
      'realtimeInput': <String, dynamic>{
        'audio': <String, dynamic>{
          'mimeType': 'audio/pcm;rate=16000',
          'data': base64Encode(pcm16Bytes),
        },
      },
    };

/// Audio-stream-end payload (TS :934-948).
Map<String, dynamic> buildAudioStreamEndPayload() => <String, dynamic>{
  'realtimeInput': <String, dynamic>{'audioStreamEnd': true},
};

/// Parsed bits of one upstream frame relevant to slice A.
class ParsedLiveFrame {
  const ParsedLiveFrame({
    this.outputText,
    this.inputText,
    this.turnComplete = false,
  });

  final String? outputText;
  final String? inputText;
  final bool turnComplete;
}

/// Pure parser for the TS shapes (live-session.ts:494-543):
/// serverContent.outputTranscription.text,
/// serverContent.inputTranscription.text, serverContent.turnComplete.
/// Malformed input parses to an empty [ParsedLiveFrame].
ParsedLiveFrame parseLiveFrame(String message) {
  Object? decoded;
  try {
    decoded = jsonDecode(message);
  } on Object {
    return const ParsedLiveFrame();
  }
  if (decoded is! Map<String, dynamic>) return const ParsedLiveFrame();
  final content = decoded['serverContent'];
  if (content is! Map<String, dynamic>) return const ParsedLiveFrame();

  String? textOf(String key) {
    final v = content[key];
    if (v is Map<String, dynamic>) {
      final t = v['text'];
      if (t is String && t.isNotEmpty) return t;
    }
    return null;
  }

  return ParsedLiveFrame(
    outputText: textOf('outputTranscription'),
    inputText: textOf('inputTranscription'),
    turnComplete: content['turnComplete'] == true,
  );
}

/// Owns the live relay session for the playground section.
///
/// Subscriptions are started on [start] and cancelled on [stop]/[dispose].
/// When a [MicInput] is injected, [start] also begins capture once the
/// relay is connected: chunks are forwarded as 16 kHz audio payloads while
/// connected, and [stop] sends the audio-stream-end marker before closing
/// (TS :934-948 semantics). A null mic keeps the text-only slice A path.
class LiveSessionController {
  LiveSessionController({
    this._client,
    PcmPlayer? player,
    this._mic,
    this._onStateChanged,
    this._onTranscript,
  }) : _player = player ?? PcmPlayer();

  final LiveSessionRelayClient? _client;
  int _generation = 0;
  Future<void>? _stopping;
  Future<void>? _captureCleanup;
  final PcmPlayer _player;
  final void Function(LiveSessionState)? _onStateChanged;
  final void Function(LiveTranscriptLine)? _onTranscript;
  final MicInput? _mic;

  final StreamController<LiveSessionState> _states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveTranscriptLine> _transcripts =
      StreamController<LiveTranscriptLine>.broadcast();

  StreamSubscription<LiveSessionFrame>? _frameSub;
  StreamSubscription<LivePcmChunk>? _pcmSub;
  StreamSubscription<LiveSessionState>? _stateSub;
  StreamSubscription<MicChunk>? _micSub;

  LiveSessionState _state = LiveSessionState.idle;
  String? _unavailableReason;

  LiveSessionState get state => _state;
  String? get unavailableReason => _unavailableReason;

  /// Why the mic is unavailable (permission denied / plugin error), when the
  /// injected capture reported a reason. Reads through the [MicReasonProbe]
  /// seam so fakes and the record plugin share one shape.
  String? get micUnavailableReason => _mic is MicReasonProbe
      ? (_mic as MicReasonProbe).micUnavailableReason
      : null;
  Stream<LiveSessionState> get stateStream => _states.stream;

  /// Whether microphone capture is currently running.
  bool get micActive => _micSub != null;
  Stream<LiveTranscriptLine> get transcripts => _transcripts.stream;

  void _emitState(LiveSessionState next) {
    _state = next;
    _unavailableReason = next == LiveSessionState.unavailable
        ? _client?.unavailableReason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
    if (next == LiveSessionState.connected) {
      _startMic();
    } else if (next == LiveSessionState.unavailable ||
        next == LiveSessionState.closed) {
      ++_generation;
      _captureCleanup = _stopCapture();
    }
    _onStateChanged?.call(next);
  }

  /// Connect (or no-op when already connected/connecting). Never throws.
  Future<LiveSessionState> start() async {
    final client = _client;
    if (client == null) {
      _emitState(LiveSessionState.unavailable);
      return _state;
    }
    final stopping = _stopping;
    if (stopping == null &&
        (_state == LiveSessionState.connected ||
            _state == LiveSessionState.connecting)) {
      return _state;
    }
    final generation = ++_generation;
    if (stopping != null) await stopping;
    if (generation != _generation) return _state;
    await _cancelSubs();
    await _captureCleanup;
    if (generation != _generation) return _state;
    _captureCleanup = null;
    _stateSub = client.stateStream.listen((next) {
      if (generation == _generation && next != _state) _emitState(next);
    });
    _pcmSub = client.pcmChunks.listen((chunk) {
      if (generation == _generation) {
        _player.enqueue(chunk.bytes, sampleRate: chunk.sampleRate);
      }
    });
    _frameSub = client.frames.listen((frame) {
      if (generation == _generation) _onFrame(frame);
    });
    try {
      final result = await client.connect(setup: buildLiveSetupMessage());
      if (generation == _generation && result != _state) _emitState(result);
      return _state;
    } on Object {
      if (generation == _generation) _emitState(LiveSessionState.unavailable);
      return _state;
    }
  }

  /// Stop playback and close the session. Never throws.
  ///
  /// TS :934-948 order on stop: end the audio stream first
  /// ([buildAudioStreamEndPayload] while still connected), then stop the
  /// mic, clear playback, and close the session.
  Future<void> stop() {
    // Invalidate callbacks before awaiting the end marker. A restart waits
    // for teardown so it cannot share the old capture or relay connection.
    ++_generation;
    return _stopping ??= _stop().whenComplete(() {
      _stopping = null;
    });
  }

  Future<void> _stop() async {
    // Cancel a pending subscribe/connect before its continuation can run.
    final connecting = _client?.state == LiveSessionState.connecting;
    final closing = connecting ? _client?.close() : null;
    await _sendAudioStreamEnd();
    await _cancelSubs();
    await (_captureCleanup ?? _stopCapture());
    await (closing ?? _client?.close());
    _state = LiveSessionState.closed;
    if (!_states.isClosed) _states.add(_state);
    _onStateChanged?.call(_state);
  }

  /// Send one text turn. Returns false (never throws) when not connected.
  Future<bool> sendText(String text) {
    if (text.trim().isEmpty) return Future.value(false);
    return _send(buildTextPayload(text));
  }

  Future<bool> _send(Map<String, dynamic> payload) async {
    final client = _client;
    if (client == null || _stopping != null ||
        _state != LiveSessionState.connected) {
      return false;
    }
    final generation = _generation;
    try {
      final ok = await client.send(jsonEncode(payload));
      if (generation != _generation) return false;
      if (!ok) _emitState(LiveSessionState.unavailable);
      return ok;
    } on Object {
      if (generation == _generation) _emitState(LiveSessionState.unavailable);
      return false;
    }
  }

  /// Begin mic capture (once per connected transition). Chunks forward as
  /// 16 kHz audio payloads while connected; anything else is dropped.
  void _startMic() {
    final mic = _mic;
    if (mic == null || _micSub != null) return;
    final generation = _generation;
    _micSub = mic.start().listen((chunk) {
      if (generation == _generation && chunk.pcm16Bytes.isNotEmpty) {
        unawaited(_send(buildAudioPayload(chunk.pcm16Bytes)));
      }
    });
  }

  /// Client-initiated stream end: only while still connected, before close.
  Future<void> _sendAudioStreamEnd() async {
    final client = _client;
    if (client == null || _micSub == null) return;
    if (_state != LiveSessionState.connected) return;
    try {
      await client.send(jsonEncode(buildAudioStreamEndPayload()));
    } on Object {
      // Fail-soft: closing proceeds regardless.
    }
  }

  Future<void> _stopCapture() async {
    final sub = _micSub;
    _micSub = null;
    if (sub != null) {
      await sub.cancel();
      try {
        await _mic?.stop();
      } on Object {
        // Fail-soft: capture is considered stopped.
      }
    }
    await _player.stopQueue();
  }

  void _onFrame(LiveSessionFrame frame) {
    final parsed = parseLiveFrame(frame.message);
    if (parsed.inputText != null) {
      _addTranscript('user', parsed.inputText!);
    }
    if (parsed.outputText != null) {
      _addTranscript('assistant', parsed.outputText!);
    }
    if (parsed.turnComplete) {
      // TS :408-409 resets the playback timeline at a new turn; here the
      // finished turn's pending tail is dropped, current chunk finishes.
      _player.clearQueue();
    }
  }

  void _addTranscript(String role, String text) {
    final line = LiveTranscriptLine(role: role, text: text);
    if (!_transcripts.isClosed) _transcripts.add(line);
    _onTranscript?.call(line);
  }

  Future<void> _cancelSubs() async {
    final frames = _frameSub;
    final pcm = _pcmSub;
    final states = _stateSub;
    _frameSub = null;
    _pcmSub = null;
    _stateSub = null;
    await frames?.cancel();
    await pcm?.cancel();
    await states?.cancel();
  }

  /// Terminal: close session, cancel subs, close streams, dispose player.
  Future<void> dispose() async {
    await stop();
    await _player.dispose();
    await _states.close();
    await _transcripts.close();
  }
}
