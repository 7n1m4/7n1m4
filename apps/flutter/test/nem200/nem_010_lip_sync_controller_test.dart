// SPDX-License-Identifier: MIT
// nem200: edge cases for LipSyncController (public API only).
// Covers stream subscription, monotonic seq updates, zero-RMS reset on
// stop/complete, and dispose safety.

import 'dart:typed_data';

import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:flutter_test/flutter_test.dart';

class _StubEngine extends TtsEngine {
  @override
  String get id => 'stub-engine';

  @override
  int get sampleRate => 1000;

  @override
  Future<Float32List> synthesize(String _) async => Float32List(0);

  @override
  void dispose() {}
}

MemoryPcmSource _source(List<double> samples, {int sampleRate = 1000}) =>
    MemoryPcmSource(sampleRate: sampleRate, channels: 1, samples: samples);

/// `count` samples of constant 0.5 -> one level frame per 50-sample window
/// (sampleRate 1000, windowMs 50), every frame level 0.5.
List<double> _loud(int count) => List<double>.filled(count, 0.5);

void main() {
  group('LipSyncController edge cases', () {
    test(
      'frames is a broadcast stream: two subscribers receive identical '
      'monotonic frames across utterances',
      () async {
        final controller = LipSyncController(
          actorId: 'actor',
          engine: _StubEngine(),
        );
        addTearDown(controller.dispose);

        final a = <LipSyncRmsData>[];
        final b = <LipSyncRmsData>[];
        controller.frames.listen(a.add);
        controller.frames.listen(b.add);

        // 150 loud samples = 3 full 50-sample windows -> seq 0,1,2 per feed.
        await controller.feed(_source(_loud(150)));
        await controller.feed(_source(_loud(150)));

        expect(a, b);
        expect(a.map((f) => f.seq), <int>[0, 1, 2, 3, 4, 5]);
        expect(a.map((f) => f.level),
            <double>[0.5, 0.5, 0.5, 0.5, 0.5, 0.5]);
        expect(a.every((f) => f.actorId == 'actor'), isTrue);
      },
    );

    test(
      'stop() after a loud utterance emits a trailing zero-RMS reset frame '
      'and keeps seq monotonic',
      () async {
        final controller = LipSyncController(
          actorId: 'actor',
          engine: _StubEngine(),
        );
        addTearDown(controller.dispose);

        final frames = <LipSyncRmsData>[];
        controller.frames.listen(frames.add);

        await controller.feed(_source(_loud(150)));
        await Future<void>.value();
        expect(frames.map((f) => f.level), <double>[0.5, 0.5, 0.5]);

        controller.stop();
        await Future<void>.value();

        // seq stayed monotonic and the final frame is the zero-RMS reset.
        final seqs = frames.map((f) => f.seq).toList();
        for (var i = 1; i < seqs.length; i++) {
          expect(seqs[i], greaterThan(seqs[i - 1]));
        }
        expect(frames.map((f) => f.level),
            <double>[0.5, 0.5, 0.5, 0.0]);
        expect(frames.last.visemes!.maxWeight, 0);
        expect(frames.last.actorId, 'actor');
      },
    );

    test(
      'loud completion with emitResetOnComplete emits a trailing '
      'zero-RMS reset frame',
      () async {
        final controller = LipSyncController(
          actorId: 'actor',
          engine: _StubEngine(),
          emitResetOnComplete: true,
        );
        addTearDown(controller.dispose);

        final frames = <LipSyncRmsData>[];
        controller.frames.listen(frames.add);

        await controller.feed(_source(_loud(150)));
        await Future<void>.value();

        // 3 windows -> seq 0,1,2 level 0.5, then a reset frame seq 3 level 0.
        expect(frames.map((f) => f.seq), <int>[0, 1, 2, 3]);
        expect(frames.map((f) => f.level),
            <double>[0.5, 0.5, 0.5, 0.0]);
        expect(frames.last.visemes!.maxWeight, 0);
      },
    );

    test('silent completion emits no trailing reset frame', () async {
      final controller = LipSyncController(
        actorId: 'actor',
        engine: _StubEngine(),
      );
      addTearDown(controller.dispose);

      final frames = <LipSyncRmsData>[];
      controller.frames.listen(frames.add);

      // 150 silent samples = 3 windows of level 0, mouth never opens.
      await controller.feed(_source(List<double>.filled(150, 0.0)));

      expect(frames.length, 3);
      expect(frames.map((f) => f.seq), <int>[0, 1, 2]);
      expect(frames.map((f) => f.level), <double>[0.0, 0.0, 0.0]);
      expect(frames.every((f) => f.visemes == null), isTrue);
    });

    test(
      'dispose() closes the stream; feed after dispose emits nothing and '
      'dispose() is safe to call twice',
      () async {
        final controller = LipSyncController(
          actorId: 'actor',
          engine: _StubEngine(),
        );
        final frames = <LipSyncRmsData>[];
        controller.frames.listen(frames.add);

        controller.dispose();
        controller.dispose(); // must not throw

        // The stream is closed: a late listener completes immediately.
        var done = false;
        controller.frames.listen(null, onDone: () => done = true);
        await Future<void>.value();
        expect(done, isTrue);

        // Feeding after dispose forwards nothing.
        await controller.feed(_source(_loud(150)));
        expect(frames, isEmpty);
      },
    );

    test(
      'stop() on an idle controller is a no-op and a later feed starts at '
      'seq 0',
      () async {
        final controller = LipSyncController(
          actorId: 'actor',
          engine: _StubEngine(),
        );
        addTearDown(controller.dispose);

        final frames = <LipSyncRmsData>[];
        controller.frames.listen(frames.add);

        controller.stop(); // nothing in flight: no frame, no throw
        expect(frames, isEmpty);

        await controller.feed(_source(_loud(50)));
        expect(frames, hasLength(1));
        expect(frames.single.seq, 0);
        expect(frames.single.level, 0.5);
      },
    );
  });
}
