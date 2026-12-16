// SPDX-License-Identifier: MIT

// Real audio OUTPUT for client-local speech. The TTS engines
// (`TtsEngine`/`WavPcmSource`, see pcm_source.dart and wav_pcm_source.dart)
// produce interleaved PCM samples in `[-1, 1]`; this player turns that PCM
// into a RIFF/WAVE `BytesSource` and plays it through `audioplayers`. It is the
// output half of the lip-sync path: the tap measures the same PCM for the
// renderer, this plays it for the user. No fabricated audio, no daemon state.

import 'dart:async';
import 'dart:typed_data';

import 'package:audioplayers/audioplayers.dart';

/// Plays interleaved signed 16-bit PCM (little-endian) through the platform
/// audio device.
///
/// One player serializes playback: a new [play] implicitly [stop]s the current
/// utterance so a queued turn never overlaps the previous one. [stop] is safe
/// to call at any time, including before the first [play].
class PcmPlayer {
  PcmPlayer({AudioPlayer? player, Future<void> Function(Uint8List wav)? queuedPlay})
      : _injected = player,
        _queuedPlay = queuedPlay {
    final p = _injected;
    if (queuedPlay == null && p != null) {
      _queueSub = p.onPlayerStateChanged.listen(_onPlayerStateChanged);
    }
  }

  final AudioPlayer? _injected;
  AudioPlayer? _lazy;
  AudioPlayer get _player {
    final injected = _injected;
    if (injected != null) return injected;
    final created = _lazy ??= AudioPlayer();
    if (_queuedPlay == null && _queueSub == null) {
      _queueSub = created.onPlayerStateChanged.listen(_onPlayerStateChanged);
    }
    return created;
  }

  void _onPlayerStateChanged(PlayerState state) {
    if (state == PlayerState.completed && _queuePlaying) {
      _queuePlaying = false;
      unawaited(_playNextQueued());
    }
  }

  bool get _hasRealPlayer => _injected != null || _queuedPlay == null;

  final Future<void> Function(Uint8List wav)? _queuedPlay;
  final List<Uint8List> _queue = <Uint8List>[];
  StreamSubscription<PlayerState>? _queueSub;
  Future<void>? _inFlight;
  Completer<void>? _clipEnd;
  int _queueGeneration = 0;
  bool _queuePlaying = false;

  /// Number of queued chunks (including the currently playing one).
  int get queuedCount => _queue.length;

  /// True while a queued chunk is being played.
  bool get isQueuePlaying => _queuePlaying;
  /// Play [pcm16Bytes] as mono 16-bit PCM at [sampleRate].
  ///
  /// The bytes are wrapped in a RIFF/WAVE container so `audioplayers` can
  /// decode them without a codec dependency. A non-positive sample rate or an
  /// empty buffer is a programming error and throws [ArgumentError] rather than
  /// playing silence.
  Future<void> play(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    if (sampleRate <= 0) {
      throw ArgumentError.value(sampleRate, 'sampleRate', 'must be positive');
    }
    if (pcm16Bytes.isEmpty) {
      throw ArgumentError('pcm16Bytes must not be empty');
    }
    _preemptQueue();
    _endClip();
    return _inFlight = _run(_wavBytes(pcm16Bytes, sampleRate));
  }

  void _preemptQueue() {
    _queue.clear();
    _queueGeneration++;
    _queuePlaying = false;
  }

  void _endClip() {
    final end = _clipEnd;
    _clipEnd = null;
    if (end != null && !end.isCompleted) end.complete();
  }

  /// Hold the filler handoff until the device completes, stops or fails.
  Future<void> playToEnd(Uint8List pcm16Bytes, {required int sampleRate}) async {
    if (sampleRate <= 0 || pcm16Bytes.isEmpty) return;
    _preemptQueue();
    _endClip();
    final end = _clipEnd = Completer<void>();
    StreamSubscription<void>? completion;
    try {
      final player = _player;
      await player.stop();
      if (!identical(_clipEnd, end)) return;
      void finish() {
        if (!end.isCompleted) end.complete();
      }
      completion = player.onPlayerComplete.listen(
        (_) => finish(),
        onError: (Object _) => finish(),
        onDone: finish,
      );
      await player.play(BytesSource(_wavBytes(pcm16Bytes, sampleRate)));
      await end.future;
    } finally {
      if (identical(_clipEnd, end)) _clipEnd = null;
      await completion?.cancel();
    }
  }

  /// Stop playback immediately. Never throws; safe before the first play.
  Future<void> stop() async {
    _endClip();
    final pending = _inFlight;
    _inFlight = null;
    try {
      if (_hasRealPlayer) await _player.stop();
    } on Object {
      // A platform audio failure on stop must not mask the caller's flow.
    }
    await pending;
  }

  Future<void> _run(Uint8List wav) async {
    try {
      await _player.stop();
      await _player.play(BytesSource(wav));
    } on Object {
      // Playback is best-effort output; a device error is reported by
      // audioplayers but must not abort the caller's synthesis flow.
    }
  }

  /// Release the underlying platform player.
  Future<void> dispose() async {
    _preemptQueue();
    _endClip();
    await _queueSub?.cancel();
    final p = _injected ?? _lazy;
    if (p != null) await p.dispose();
  }

  /// Queue one PCM chunk for sequential playback.
  ///
  /// The first chunk starts immediately; later chunks wait until the current
  /// chunk completes (see [AudioPlayer.onPlayerStateChanged]). Empty or
  /// invalid input is dropped rather than thrown so a streaming caller never
  /// crashes on a bad frame.
  void enqueue(Uint8List pcm16Bytes, {int sampleRate = 24000}) {
    if (sampleRate <= 0 || pcm16Bytes.isEmpty) return;
    _queue.add(_wavBytes(pcm16Bytes, sampleRate));
    if (!_queuePlaying) unawaited(_playNextQueued());
  }

  /// Clear every pending chunk and stop playback. Bumps the generation so
  /// late chunks arriving after the stop are dropped by the caller guard
  /// in [LiveSessionController] (frames are session-filtered there).
  Future<void> stopQueue() async {
    _preemptQueue();
    await stop();
  }

  /// Drop pending chunks only; the current chunk keeps playing (it has
  /// already been dequeued). Used on turnComplete so the finished turn's
  /// tail does not spill into the next turn.
  void clearQueue() {
    _queue.clear();
  }

  Future<void> _playNextQueued() async {
    if (_queuePlaying || _queue.isEmpty) return;
    final generation = _queueGeneration;
    final wav = _queue.removeAt(0);
    _queuePlaying = true;
    try {
      final playQueued = _queuedPlay;
      if (playQueued != null) {
        await playQueued(wav);
        if (generation != _queueGeneration) return;
        _queuePlaying = false;
        unawaited(_playNextQueued());
      } else {
        // play() resolves once playback starts; _queuePlaying stays true
        // until the completed event above chains the next chunk.
        await _player.play(BytesSource(wav));
      }
    } on Object {
      // Best-effort output, same contract as [_run].
      if (generation == _queueGeneration) {
        _queuePlaying = false;
        if (_queuedPlay != null) unawaited(_playNextQueued());
      }
    }
  }

  /// Chaining hook for tests with an injected [_queuedPlay].
  void completeQueuedChunk() {
    if (_queue.isNotEmpty && !_queuePlaying) unawaited(_playNextQueued());
  }

  /// Wrap signed 16-bit little-endian PCM in a minimal mono RIFF/WAVE header.
  static Uint8List _wavBytes(Uint8List pcm, int sampleRate) {
    const headerBytes = 44;
    const channels = 1;
    const bitsPerSample = 16;
    final byteRate = sampleRate * channels * bitsPerSample ~/ 8;
    const blockAlign = channels * bitsPerSample ~/ 8;
    final out = Uint8List(headerBytes + pcm.length);
    final view = ByteData.sublistView(out);
    var o = 0;
    void ascii(String s) {
      for (final c in s.codeUnits) {
        out[o++] = c;
      }
    }

    void u16(int v) {
      view.setUint16(o, v, Endian.little);
      o += 2;
    }

    void u32(int v) {
      view.setUint32(o, v, Endian.little);
      o += 4;
    }

    ascii('RIFF');
    u32(out.length - 8);
    ascii('WAVE');
    ascii('fmt ');
    u32(16);
    u16(1); // PCM
    u16(channels);
    u32(sampleRate);
    u32(byteRate);
    u16(blockAlign);
    u16(bitsPerSample);
    ascii('data');
    u32(pcm.length);
    out.setRange(headerBytes, out.length, pcm);
    return out;
  }
}
