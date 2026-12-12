// SPDX-License-Identifier: GPL-3.0-or-later
//
// Live relay (text slice A) controller: owns one [LiveSessionRelayClient]
// lifecycle, routes decoded PCM chunks to the queue-mode [PcmPlayer], and
// parses transcript/turnComplete from raw frames. TS reference:
// packages/stage-ui/src/stores/modules/live-session.ts (handleLiveFrame
// :382-560, sendText :870-907, sendRealtimeAudio :909-932).
//
// Slice A is text-only: NO microphone wiring. [buildAudioPayload] is the
// ready-for-slice-B builder (16 kHz base64 PCM, per TS :920-927) with no
// capture feeding it yet.
//
// Every public call is fail-soft: nothing throws to the UI. Unavailable /
// closed / errors land in [state]/[unavailableReason] instead.

import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import '../../daemon_client/live_session_client.dart';
import '../../speech/pcm_player.dart';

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

/// Audio send payload, ready for slice B mic capture (TS :920-927).
/// No mic feeds this in slice A.
Map<String, dynamic> buildAudioPayload(Uint8List pcm16Bytes) =>
    <String, dynamic>{
      'realtimeInput': <String, dynamic>{
        'audio': <String, dynamic>{
          'mimeType': 'audio/pcm;rate=16000',
          'data': base64Encode(pcm16Bytes),
        },
      },
    };

/// Audio-stream-end payload, ready for slice B (TS :934-948).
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
/// [clientFactory] defaults to wrapping the given [LiveSessionRelayClient]
/// getter lazily so tests can inject fakes; [player] defaults to a fresh
/// queue-mode [PcmPlayer]. Subscriptions are started on [start] and
/// cancelled on [stop]/[dispose].
class LiveSessionController {
  LiveSessionController({
    LiveSessionRelayClient? client,
    PcmPlayer? player,
    void Function(LiveSessionState state)? onStateChanged,
    void Function(LiveTranscriptLine line)? onTranscript,
  }) : _client = client,
       _player = player ?? PcmPlayer(),
       _onStateChanged = onStateChanged,
       _onTranscript = onTranscript;

  LiveSessionRelayClient? _client;
  final PcmPlayer _player;
  final void Function(LiveSessionState)? _onStateChanged;
  final void Function(LiveTranscriptLine)? _onTranscript;

  final StreamController<LiveSessionState> _states =
      StreamController<LiveSessionState>.broadcast();
  final StreamController<LiveTranscriptLine> _transcripts =
      StreamController<LiveTranscriptLine>.broadcast();

  StreamSubscription<LiveSessionFrame>? _frameSub;
  StreamSubscription<LivePcmChunk>? _pcmSub;
  StreamSubscription<LiveSessionState>? _stateSub;

  LiveSessionState _state = LiveSessionState.idle;
  String? _unavailableReason;

  LiveSessionState get state => _state;
  String? get unavailableReason => _unavailableReason;
  Stream<LiveSessionState> get stateStream => _states.stream;
  Stream<LiveTranscriptLine> get transcripts => _transcripts.stream;

  void _emitState(LiveSessionState next) {
    _state = next;
    _unavailableReason = next == LiveSessionState.unavailable
        ? _client?.unavailableReason
        : _unavailableReason;
    if (!_states.isClosed) _states.add(next);
    _onStateChanged?.call(next);
    if (next == LiveSessionState.unavailable ||
        next == LiveSessionState.closed) {
      unawaited(_player.stopQueue());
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
  Future<void> stop() async {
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
  }

  /// Terminal: close session, cancel subs, close streams, dispose player.
  Future<void> dispose() async {
    await stop();
    await _player.dispose();
    await _states.close();
    await _transcripts.close();
  }
}
