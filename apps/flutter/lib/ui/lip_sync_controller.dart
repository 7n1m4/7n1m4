// SPDX-License-Identifier: MIT

// App-level bridge from client-local TTS PCM to the observable renderer.
// A frame only exists when a real TtsEngine produced PCM and AmplitudeTap
// measured it; no daemon-published lip_sync.rms and no fabricated envelopes.

import 'dart:async';

import '../speech/speech.dart';
import '../speech/viseme_analyzer.dart';

/// Feeds real TTS PCM through [LipSyncGenerator] and exposes the resulting
/// client-stamped frames to [LipSyncRenderer].
///
/// Each utterance gets a fresh generator, but `seq` must stay monotonic for
/// the actor across utterances: every downstream sink (LipSyncRenderer, the
/// stage surface) keeps a persistent `_lastSeq` and drops frames with
/// `seq <= last`. The controller therefore carries a high-water mark
/// ([_nextSeq]) across utterances and seeds each new generator with it.
class LipSyncController {
  LipSyncController({
    required this.actorId,
    required this.engine,
    DateTime Function()? now,
    this.emitResetOnComplete = false,
  }) : _now = now ?? DateTime.now;

  final String actorId;
  final TtsEngine engine;
  final DateTime Function() _now;
  final bool emitResetOnComplete;
  AbortHandle? _abort;

  /// Next `seq` value to hand out. Never decreases for the life of this
  /// controller, so sinks that drop non-increasing frames accept every
  /// utterance, not just the first.
  int _nextSeq = 0;
  double _lastLevel = 0.0;
  bool _visemesOpen = false;

  final StreamController<LipSyncRmsData> _frames =
      StreamController<LipSyncRmsData>.broadcast();

  /// Stamped frames for the renderer. The controller owns the stream; callers
  /// must not close it.
  Stream<LipSyncRmsData> get frames => _frames.stream;

  /// Synthesize [text] locally and stream its measured RMS frames.
  ///
  /// Throws [TtsEngineUnavailable] (or any engine failure) before emitting a
  /// frame when no real PCM is available: a missing model is loud, never
  /// silent fabrication.
  Future<void> speak(String text, {AbortHandle? abort}) async {
    final source = await engine.synthesizeToSource(text);
    await _drain(source, abort: abort);
  }

  /// Consume an already-produced PCM source (used by engines that own their
  /// own synthesis pipeline). Only real samples reach the tap.
  Future<void> feed(PcmSource source, {AbortHandle? abort}) =>
      _drain(source, abort: abort);

  Future<void> _drain(PcmSource source, {AbortHandle? abort}) async {
    _abort?.abort();
    final handle = abort ?? AbortHandle();
    _abort = handle;
    // Seed this utterance's generator with the running high-water mark so
    // frames continue where the last utterance stopped instead of restarting
    // at 0 (which downstream sinks would drop as stale).
    final generator = LipSyncGenerator(
      actorId: actorId,
      source: source,
      abort: handle,
      now: _now,
      seqOffset: _nextSeq,
    );
    try {
      await for (final frame in generator.frames()) {
        if (_frames.isClosed || !identical(_abort, handle)) break;
        _lastLevel = frame.level;
        _visemesOpen = (frame.visemes?.maxWeight ?? 0) > 0;
        _frames.add(frame);
        _nextSeq = frame.seq + 1;
      }
    } finally {
      if (identical(_abort, handle)) {
        _abort = null;
        if (emitResetOnComplete || _visemesOpen) _emitResetIfOpen();
      }
    }
  }

  void _emitResetIfOpen() {
    if (_frames.isClosed || (_lastLevel == 0.0 && !_visemesOpen)) return;
    _lastLevel = 0.0;
    _visemesOpen = false;
    _frames.add(
      LipSyncRmsData(
        actorId: actorId,
        level: 0.0,
        visemes: VisemeWeights.zero,
        seq: _nextSeq++,
        tsMs: _now().millisecondsSinceEpoch,
      ),
    );
  }

  /// Abort the in-flight source and emit a trailing zero-RMS reset frame when
  /// the mouth is open so downstream renderers close cleanly.
  void stop() {
    _abort?.abort();
    _abort = null;
    _emitResetIfOpen();
  }

  void dispose() {
    _abort?.abort();
    _abort = null;
    _emitResetIfOpen();
    _frames.close();
    engine.dispose();
  }
}
