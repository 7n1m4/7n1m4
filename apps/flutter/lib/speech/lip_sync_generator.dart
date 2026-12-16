// SPDX-License-Identifier: MIT

// bridges local PCM tap to LipSyncRmsData and feeds the Flutter renderer's
// local lip-sync sink; frames are client-stamped and never daemon-published.

import 'dart:async';

import 'amplitude_frame.dart';
import 'amplitude_tap.dart';
import 'lip_sync_rms_data.dart';
import 'pcm_source.dart';

/// Converts a [PcmSource]'s amplitude frames into client-stamped
/// [LipSyncRmsData] frames. One output frame per amplitude window, no output
/// for [AmplitudeDone] (the stream simply completes).
///
/// [seqOffset] is added to every emitted `seq`. It lets a caller that creates
/// a fresh generator per utterance keep the wire sequence monotonic across
/// utterances for one actor by passing the next unused value. Defaults to 0
/// (a stand-alone generator numbers from 0).
class LipSyncGenerator {
  LipSyncGenerator({
    required this.actorId,
    required PcmSource source,
    required AbortHandle abort,
    this.windowMs = 50,
    DateTime Function()? now,
    int seqOffset = 0,
    this.emitResetOnDone = false,
  }) : _tap = AmplitudeTap(source: source, abort: abort, windowMs: windowMs),
       _now = now ?? DateTime.now,
       _seq = seqOffset;

  final String actorId;
  final int windowMs;
  final bool emitResetOnDone;
  final AmplitudeTap _tap;
  final DateTime Function() _now;

  int _seq;

  /// Next unused sequence number after all frames emitted so far.
  int get nextSeq => _seq;

  /// Start (or restart) the stream. A generator keeps its seq counter across
  /// restarts so frames stay monotonic for the actor.
  Stream<LipSyncRmsData> frames() async* {
    var lastLevel = 0.0;
    await for (final frame in _tap.run()) {
      final level = switch (frame) {
        AmplitudeLevel(:final double level) => level,
        AmplitudeDone() => null,
      };
      if (level == null) {
        if (emitResetOnDone && lastLevel > 0.0) {
          lastLevel = 0.0;
          yield LipSyncRmsData(
            actorId: actorId,
            level: 0.0,
            seq: _seq++,
            tsMs: _now().millisecondsSinceEpoch,
          );
        }
        continue;
      }
      lastLevel = level;
      yield LipSyncRmsData(
        actorId: actorId,
        level: level,
        seq: _seq++,
        tsMs: _now().millisecondsSinceEpoch,
      );
    }
    if (emitResetOnDone && lastLevel > 0.0) {
      yield LipSyncRmsData(
        actorId: actorId,
        level: 0.0,
        seq: _seq++,
        tsMs: _now().millisecondsSinceEpoch,
      );
    }
  }
}
