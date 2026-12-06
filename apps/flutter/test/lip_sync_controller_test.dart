// SPDX-License-Identifier: GPL-3.0-or-later

// Regression coverage for the per-utterance seq reset: LipSyncController
// creates a fresh LipSyncGenerator per utterance, but downstream sinks
// (LipSyncRenderer, the stage surface) keep a persistent `_lastSeq` and drop
// frames whose seq is not greater than the last seen. The controller must
// therefore keep the wire `seq` monotonic across utterances.

import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';

class _MemoryEngine extends TtsEngine {
  _MemoryEngine(this._samplesPerUtterance);

  final List<double> _samplesPerUtterance;
  int calls = 0;

  @override
  String get id => 'memory-engine';

  @override
  int get sampleRate => 100;

  @override
  Future<Float32List> synthesize(String text) async =>
      Float32List.fromList(_samplesPerUtterance);

  @override
  Future<PcmSource> synthesizeToSource(String text) async {
    calls++;
    return MemoryPcmSource(
      sampleRate: sampleRate,
      channels: 1,
      samples: _samplesPerUtterance,
    );
  }

  @override
  void dispose() {}
}

void main() {
  test('seq stays monotonic across utterances of one controller', () async {
    // 5 samples @100 Hz, 50 ms window => exactly one frame per utterance.
    final engine = _MemoryEngine(List<double>.filled(5, 0.5));
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);

    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    await controller.speak('first');
    await controller.speak('second');
    await controller.speak('third');

    expect(frames, hasLength(3));
    expect(frames.map((f) => f.seq).toList(), <int>[0, 1, 2]);
  });

  test(
    'frames from every utterance pass a persistent last-seq guard',
    () async {
      final engine = _MemoryEngine(List<double>.filled(5, 0.5));
      final controller = LipSyncController(actorId: 'pet', engine: engine);
      addTearDown(controller.dispose);

      final accepted = <LipSyncRmsData>[];
      int? lastSeq;
      final sub = controller.frames.listen((frame) {
        // Mirror of the sink-side guard in LipSyncRenderer/StageRenderState.
        if (lastSeq != null && frame.seq <= lastSeq!) return;
        lastSeq = frame.seq;
        accepted.add(frame);
      });
      addTearDown(sub.cancel);

      await controller.speak('one');
      await controller.speak('two');

      expect(
        accepted,
        hasLength(2),
        reason: 'the second utterance must not be dropped as stale',
      );
      expect(accepted.map((f) => f.seq).toList(), <int>[0, 1]);
    },
  );
}
