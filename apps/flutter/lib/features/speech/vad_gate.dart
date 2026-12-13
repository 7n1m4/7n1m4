// SPDX-License-Identifier: GPL-3.0-or-later
//
// Client-local voice-activity gate for the dictation path: drops silence
// frames before they are streamed to the daemon STT session, so silence
// costs nothing upstream and cannot hallucinate transcripts. This is an
// energy (RMS) gate, not an ML model — the TS reference (`workers/vad/vad.ts`)
// runs Silero with `speechThreshold` 0.3 / `exitThreshold` 0.1,
// `minSilenceDurationMs` 400 (the hangover below) and `speechPadMs` 80
// (the pre-roll below); those two timings carry over, while the model's
// probability threshold maps onto an RMS level via [VadGate.fromSettings]
// because the persisted `vadThreshold` setting (default 0.6) is a Silero
// probability, not a sample amplitude. No speech is ever fabricated: the
// gate only holds or releases the frames it is handed.

import 'dart:math' as math;
import 'dart:typed_data';

import '../../speech/mic_input.dart';

/// Per-frame duration the TS Silero config hangs over after the last
/// speech frame (`minSilenceDurationMs: 400`).
const Duration kVadHangover = Duration(milliseconds: 400);

/// Leading frames kept before a speech onset so word starts are not
/// clipped (`speechPadMs: 80` in the TS config).
const Duration kVadPreRoll = Duration(milliseconds: 80);

/// RMS amplitude of a PCM16 chunk, normalized to 0..1 (sample / 32768).
/// Interleaved multi-channel chunks are pooled across channels.
double pcm16Rms(MicChunk chunk) {
  final bytes = chunk.pcm16Bytes;
  final samples = bytes.lengthInBytes ~/ 2;
  if (samples == 0) return 0;
  final data = ByteData.sublistView(bytes);
  var sum = 0.0;
  for (var i = 0; i < samples; i++) {
    final v = data.getInt16(i * 2, Endian.little) / 32768;
    sum += v * v;
  }
  return math.sqrt(sum / samples);
}

/// Stateful silence gate over mic chunks.
///
/// A chunk is speech when its [pcm16Rms] clears [entryLevel]; once in
/// speech, chunks keep passing until [hangover] of silence has elapsed
/// (hysteresis via the lower [exitLevel]). While silent, the most recent
/// [preRoll] worth of chunks is buffered and flushed ahead of the next
/// speech chunk so onsets are not clipped.
///
/// [frameDuration] converts chunk durations into frame counts; callers
/// with a fixed chunk cadence (the record plugin) pass the nominal value,
/// and [filter] falls back to estimating from `sampleRate` when unset.
class VadGate {
  VadGate({
    required this.entryLevel,
    required this.exitLevel,
    this.hangover = kVadHangover,
    this.preRoll = kVadPreRoll,
    this.frameDuration,
  });

  /// Gate built from the persisted hearing settings
  /// (`settings/hearing`: `vadThreshold`, default 0.6, a Silero
  /// probability in (0, 1]; `detectionMode`, `vad` by default).
  ///
  /// The probability maps onto RMS amplitude as a fraction of the
  /// typical speech RMS (~0.1 full-scale): entry at `threshold * 0.1`,
  /// exit at one third of entry (mirroring the TS 0.3 → 0.1 hysteresis
  /// ratio). At the 0.6 default that is entry ≈ 0.06, exit ≈ 0.02 —
  /// quiet room tone stays below, ordinary speech clears it.
  /// `detectionMode: manual` (or an out-of-range / unparseable threshold)
  /// disables the gate: `null` means pass everything through.
  factory VadGate.fromSettings(Map<String, dynamic>? hearing) {
    if (hearing == null) return VadGate.disabled();
    if (hearing['detectionMode'] == 'manual') return VadGate.disabled();
    final raw = hearing['vadThreshold'];
    if (raw is! num) return VadGate.disabled();
    final threshold = raw.toDouble();
    if (threshold <= 0 || threshold > 1) return VadGate.disabled();
    final entry = threshold * 0.1;
    return VadGate(entryLevel: entry, exitLevel: entry / 3);
  }

  /// A gate that passes every chunk (used for `manual` detection mode and
  /// when no hearing settings are available).
  factory VadGate.disabled() =>
      VadGate(entryLevel: double.infinity, exitLevel: double.infinity);

  /// RMS level that starts speech from silence.
  final double entryLevel;

  /// RMS level that ends speech once hangover elapses.
  final double exitLevel;

  /// Trailing silence kept after the last speech chunk before the gate
  /// closes.
  final Duration hangover;

  /// Leading silence flushed ahead of a speech onset.
  final Duration preRoll;

  /// Nominal chunk duration; when null, estimated from each chunk's
  /// sample count and rate.
  final Duration? frameDuration;

  final List<MicChunk> _preRollBuffer = <MicChunk>[];
  bool _inSpeech = false;
  Duration _silenceSinceSpeech = Duration.zero;

  bool get enabled => entryLevel.isFinite;

  void reset() {
    _preRollBuffer.clear();
    _inSpeech = false;
    _silenceSinceSpeech = Duration.zero;
  }

  /// Returns the chunks to forward for [chunk]: the buffered pre-roll plus
  /// the chunk itself when speech starts or continues (hangover included),
  /// otherwise nothing.
  List<MicChunk> filter(MicChunk chunk) {
    if (!enabled) return <MicChunk>[chunk];
    final rms = pcm16Rms(chunk);
    final duration = _chunkDuration(chunk);
    if (!_inSpeech) {
      if (rms >= entryLevel) {
        _inSpeech = true;
        _silenceSinceSpeech = Duration.zero;
        final flush = <MicChunk>[..._preRollBuffer, chunk];
        _preRollBuffer.clear();
        return flush;
      }
      _preRollBuffer.add(chunk);
      _trimPreRoll();
      return const <MicChunk>[];
    }
    if (rms >= exitLevel) {
      _silenceSinceSpeech = Duration.zero;
      return <MicChunk>[chunk];
    }
    _silenceSinceSpeech += duration;
    if (_silenceSinceSpeech > hangover) {
      _inSpeech = false;
      _silenceSinceSpeech = Duration.zero;
      _preRollBuffer
        ..clear()
        ..add(chunk);
      _trimPreRoll();
      return const <MicChunk>[];
    }
    return <MicChunk>[chunk];
  }

  Duration _chunkDuration(MicChunk chunk) {
    final fixed = frameDuration;
    if (fixed != null) return fixed;
    final samples = chunk.pcm16Bytes.lengthInBytes ~/ 2;
    final perChannel =
        chunk.channels > 0 ? samples ~/ chunk.channels : samples;
    if (chunk.sampleRate <= 0 || perChannel == 0) return Duration.zero;
    return Duration(
      microseconds: (perChannel * Duration.microsecondsPerSecond) ~/
          chunk.sampleRate,
    );
  }

  void _trimPreRoll() {
    var total = Duration.zero;
    for (final c in _preRollBuffer) {
      total += _chunkDuration(c);
    }
    while (_preRollBuffer.length > 1 && total > preRoll) {
      total -= _chunkDuration(_preRollBuffer.first);
      _preRollBuffer.removeAt(0);
    }
  }
}
