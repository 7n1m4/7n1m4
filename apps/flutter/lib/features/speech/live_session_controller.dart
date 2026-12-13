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
    LiveSessionRelayClient? client,
    PcmPlayer? player,
    MicInput? mic,
    void Function(LiveSessionState state)? onStateChanged,
    void Function(LiveTranscriptLine line)? onTranscript,
  }) : _client = client,
       _player = player ?? PcmPlayer(),
       _mic = mic,
       _onStateChanged = onStateChanged,
       _onTranscript = onTranscript;

  LiveSessionRelayClient? _client;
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
    _onStateChanged?.call(next);
    if (next == LiveSessionState.connected) {
      _startMic();
    }
    if (next == LiveSessionState.unavailable ||
        next == LiveSessionState.closed) {
      unawaited(_player.stopQueue());
      _stopMicStreamEnd();
    }
  }

  /// Connect (or no-op when already connected/connecting). Never throws.
  Future<LiveSessionState> start() async {
    final client = _client;
    if (client == null) {
      _emitState(LiveSessionState.unavailable);
      return _state;
    }
    if (_state == LiveSessionState.connected ||
        _state == LiveSessionState.connecting) {
      return _state;
    }
    await _cancelSubs();
    _stateSub = client.stateStream.listen(_emitState);
    _pcmSub = client.pcmChunks.listen(
      (chunk) => _player.enqueue(chunk.bytes, sampleRate: chunk.sampleRate),
    );
    _frameSub = client.frames.listen(_onFrame);
    try {
      final result = await client.connect(setup: buildLiveSetupMessage());
      if (result != _state) _emitState(result);
      return _state;
    } on Object {
      _emitState(LiveSessionState.unavailable);
      return _state;
    }
  }

  /// Stop playback and close the session. Never throws.
  ///
  /// TS :934-948 order on stop: end the audio stream first
  /// ([buildAudioStreamEndPayload] while still connected), then stop the
  /// mic, clear playback, and close the session.
  Future<void> stop() async {
    await _sendAudioStreamEnd();
    await _stopMic();
    await _player.stopQueue();
    try {
      await _client?.close();
    } on Object {
      // Fail-soft: local state still lands in closed below.
    }
    await _cancelSubs();
    _emitState(LiveSessionState.closed);
  }

  /// Send one text turn. Returns false (never throws) when not connected.
  Future<bool> sendText(String text) async {
    final client = _client;
    if (client == null || text.trim().isEmpty) return false;
    if (_state != LiveSessionState.connected) return false;
    try {
      final ok = await client.send(jsonEncode(buildTextPayload(text)));
      if (!ok) _emitState(LiveSessionState.unavailable);
      return ok;
    } on Object {
      _emitState(LiveSessionState.unavailable);
      return false;
    }
  }

  /// Begin mic capture (once per connected transition). Chunks forward as
  /// 16 kHz audio payloads while connected; anything else is dropped.
  void _startMic() {
    final mic = _mic;
    if (mic == null || _micSub != null) return;
    _micSub = mic.start().listen(_onMicChunk);
  }

  void _onMicChunk(MicChunk chunk) {
    if (_state != LiveSessionState.connected) return;
    final client = _client;
    if (client == null || chunk.pcm16Bytes.isEmpty) return;
    unawaited(
      client
          .send(jsonEncode(buildAudioPayload(chunk.pcm16Bytes)))
          .then((ok) {
            if (!ok) _emitState(LiveSessionState.unavailable);
          })
          .onError((Object _, StackTrace _) {
            _emitState(LiveSessionState.unavailable);
          }),
    );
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

  /// Server-initiated teardown: stop capture without a stream-end send;
  /// the transport is already gone.
  void _stopMicStreamEnd() {
    final sub = _micSub;
    _micSub = null;
    unawaited(_stopMicCancel(sub));
  }

  Future<void> _stopMicCancel(StreamSubscription<MicChunk>? sub) async {
    await sub?.cancel();
    try {
      await _mic?.stop();
    } on Object {
      // Fail-soft: capture is considered stopped.
    }
  }

  Future<void> _stopMic() async {
    final sub = _micSub;
    _micSub = null;
    await _stopMicCancel(sub);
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
    await _frameSub?.cancel();
    await _pcmSub?.cancel();
    await _stateSub?.cancel();
    _frameSub = null;
    _pcmSub = null;
    _stateSub = null;
    await _micSub?.cancel();
    _micSub = null;
  }

  /// Terminal: close session, cancel subs, close streams, dispose player.
  Future<void> dispose() async {
    await stop();
    await _player.dispose();
    await _states.close();
    await _transcripts.close();
  }
}
