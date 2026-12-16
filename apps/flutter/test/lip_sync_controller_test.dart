// SPDX-License-Identifier: MIT

// Regression coverage for the per-utterance seq reset: LipSyncController
// creates a fresh LipSyncGenerator per utterance, but downstream sinks
// (LipSyncRenderer, the stage surface) keep a persistent `_lastSeq` and drop
// frames whose seq is not greater than the last seen. The controller must
// therefore keep the wire `seq` monotonic across utterances.

import 'dart:async';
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

class _GatedPcmSource implements PcmSource {
  final Completer<void> gate = Completer<void>();
  @override
  int get sampleRate => 100;
  @override
  int get channels => 1;
  @override
  Stream<double> open() async* {
    for (var i = 0; i < 5; i++) {
      yield 0.5;
    }
    await gate.future;
    for (var i = 0; i < 5; i++) {
      yield 0.5;
    }
  }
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

  test('Speech resumes after silence with ordered frames', () async {
    final engine = _MemoryEngine(<double>[]);
    final controller = LipSyncController(actorId: 'pet', engine: engine);
    addTearDown(controller.dispose);

    // Sink-side mock mouth state, guarded exactly like the real sink: a
    // frame with seq <= lastSeq is stale and must not move the mouth.
    double mouthLevel = 0;
    int? lastSeq;
    final accepted = <LipSyncRmsData>[];
    void apply(LipSyncRmsData frame) {
      if (lastSeq != null && frame.seq <= lastSeq!) return;
      lastSeq = frame.seq;
      mouthLevel = frame.level;
      accepted.add(frame);
    }

    final sub = controller.frames.listen(apply);
    addTearDown(sub.cancel);

    Future<void> feedLevel(double level) => controller.feed(
      MemoryPcmSource(
        sampleRate: 100,
        channels: 1,
        // 5 samples @100 Hz == one 50 ms window/frame.
        samples: List<double>.filled(5, level),
      ),
    );

    await feedLevel(0.8); // loud
    expect(mouthLevel, 0.8);
    await feedLevel(0); // silence closes the mouth
    expect(mouthLevel, 0);
    await feedLevel(0.8); // speech resumes
    expect(mouthLevel, 0.8);

    // A stale (replay/reordered) frame arriving after the resume must be
    // dropped without snapping the mouth shut.
    apply(
      const LipSyncRmsData(actorId: 'pet', level: 0, seq: 0, tsMs: 0),
    );

    expect(accepted.map((f) => f.seq).toList(), <int>[0, 1, 2]);
    expect(accepted.map((f) => f.level).toList(), <double>[0.8, 0, 0.8]);
    expect(lastSeq, 2);
    expect(mouthLevel, 0.8);
  });

  test('stop with pending frames then restart keeps seq monotonic', () async {
    final controller = LipSyncController(
      actorId: 'pet',
      engine: _MemoryEngine(<double>[]),
    );
    addTearDown(controller.dispose);
    final frames = <LipSyncRmsData>[];
    final firstFrame = Completer<void>();
    final sub = controller.frames.listen((f) {
      frames.add(f);
      if (!firstFrame.isCompleted) firstFrame.complete();
    });
    addTearDown(sub.cancel);
    final gated = _GatedPcmSource();
    final feeding = controller.feed(gated);
    await firstFrame.future;
    controller.stop();
    gated.gate.complete();
    await feeding;
    expect(frames.map((f) => f.seq).toList(), <int>[0, 1]);
    expect(frames.last.level, 0.0);
    await controller.feed(
      MemoryPcmSource(
        sampleRate: 100,
        channels: 1,
        samples: List<double>.filled(5, 0.8),
      ),
    );
    expect(frames.map((f) => f.seq).toList(), <int>[0, 1, 2]);
    expect(frames.last.level, 0.8);
  });
}
