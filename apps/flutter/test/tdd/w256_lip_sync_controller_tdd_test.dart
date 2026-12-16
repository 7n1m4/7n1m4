// SPDX-License-Identifier: MIT
// W256: missed branch at lip_sync_controller.dart:68
//   if (_frames.isClosed || !identical(_abort, handle)) break;
// The tap suppresses post-abort samples, so the only way a frame reaches
// that check with a dead handle is emitted (by the generator) before the
// abort/supersede lands but delivered to _drain after it. The deterministic
// trigger is a synchronous second feed() from inside the frames listener:
// the second _drain aborts the first handle and installs its own before the
// first drain loop resumes, so the first drain breaks on the next frame the
// generator yields instead of forwarding it. The gated source proves the old
// utterance had queued frames (seq 1 and 2 at level 0.5) that never appear:
// only the superseding utterance's frame (level 0.8) follows seq 0.

import 'dart:async';
import 'dart:typed_data';

import 'package:anima_control/speech/speech.dart';
import 'package:anima_control/ui/lip_sync_controller.dart';
import 'package:flutter_test/flutter_test.dart';

class _StubEngine extends TtsEngine {
  @override
  String get id => 'stub-engine';

  @override
  int get sampleRate => 100;

  @override
  Future<Float32List> synthesize(String text) async => Float32List(0);

  @override
  void dispose() {}
}

/// Yields one full 50 ms window, parks on [gate], then queues two more
/// windows of 0.5 level. If the first drain loop were not broken at the
/// line-68 guard after a supersede, seq 1 and seq 2 would both be forwarded.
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
    for (var i = 0; i < 10; i++) {
      yield 0.5;
    }
  }
}

class _FixedPcmSource implements PcmSource {
  _FixedPcmSource(this.level);

  final double level;

  @override
  int get sampleRate => 100;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => Stream<double>.fromIterable(
    List<double>.filled(5, level),
  );
}

/// Yields one microtask at a time until [condition] holds. Bounded so a
/// broken implementation fails fast instead of hanging the test.
Future<void> _pumpUntil(bool Function() condition) async {
  for (var i = 0; i < 1000 && !condition(); i++) {
    await Future<void>.value();
  }
}

void main() {
  test(
    'superseding feed breaks the old drain loop: queued old frames never '
    'reach the sink, new utterance continues seq',
    () async {
      final controller = LipSyncController(
        actorId: 'pet',
        engine: _StubEngine(),
      );
      addTearDown(controller.dispose);

      final frames = <LipSyncRmsData>[];
      Future<void>? superseding;
      var superseded = false;
      final sub = controller.frames.listen((frame) {
        frames.add(frame);
        if (!superseded) {
          superseded = true;
          // Synchronous supersede from inside the sink listener: the new
          // _drain aborts the old handle and installs its own before the
          // old drain loop resumes, exercising the line-68 break.
          superseding ??= controller.feed(_FixedPcmSource(0.8));
        }
      });
      addTearDown(sub.cancel);

      final gated = _GatedPcmSource();
      final oldFeed = controller.feed(gated);
      // Pump microtasks until frame seq 0 is delivered and the synchronous
      // supersede has installed the new handle. No timers involved.
      await _pumpUntil(() => superseded);
      expect(superseded, isTrue);
      await _pumpUntil(
        () => frames.map((f) => f.seq).join(',') == '0,1' ||
            frames.any((f) => f.level == 0.8),
      );
      await superseding!;
      await _pumpUntil(
        () => frames.map((f) => f.seq).join(',') == '0,1',
      );
      expect(frames.map((f) => f.seq).toList(), <int>[0, 1]);
      expect(frames.map((f) => f.level).toList(), <double>[0.5, 0.8]);

      gated.gate.complete();
      await oldFeed;
      await superseding!;
      await _pumpUntil(() => frames.length >= 2);

      // The two 0.5 windows queued behind the gate in the old source must
      // not appear: the old drain loop broke at line 68 instead of
      // forwarding them.
      expect(frames.map((f) => f.seq).toList(), <int>[0, 1]);
      expect(frames.map((f) => f.level).toList(), <double>[0.5, 0.8]);
      expect(frames.every((f) => f.actorId == 'pet'), isTrue);
    },
  );

  test(
    'disposing mid-stream closes the sink; the in-flight drain breaks at '
    'the closed-frames arm of line 68 and forwards nothing further',
    () async {
      final controller = LipSyncController(
        actorId: 'pet',
        engine: _StubEngine(),
      );
      final frames = <LipSyncRmsData>[];
      var superseded = false;
      Future<void>? superseding;
      final sub = controller.frames.listen((frame) {
        frames.add(frame);
        if (!superseded) {
          superseded = true;
          superseding ??= controller.feed(_FixedPcmSource(0.8));
        }
      });
      addTearDown(sub.cancel);

      final gated = _GatedPcmSource();
      final oldFeed = controller.feed(gated);
      await _pumpUntil(() => superseded);
      expect(superseded, isTrue);
      await _pumpUntil(() => frames.length >= 2);
      expect(frames.map((f) => f.seq).toList(), <int>[0, 1]);

      controller.dispose();
      gated.gate.complete();
      await oldFeed;
      await superseding!;

      expect(frames.map((f) => f.seq).toList(), <int>[0, 1]);
      expect(frames.map((f) => f.level).toList(), <double>[0.5, 0.8]);
    },
  );

  test('empty source emits no frames and seq resumes at next non-empty feed',
      () async {
    final controller = LipSyncController(
      actorId: 'pet',
      engine: _StubEngine(),
    );
    addTearDown(controller.dispose);

    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    await controller.feed(
      MemoryPcmSource(sampleRate: 100, channels: 1, samples: const <double>[]),
    );
    expect(frames, isEmpty);

    await controller.feed(_FixedPcmSource(0.5));
    expect(frames, hasLength(1));
    expect(frames.single.seq, 0);
    expect(frames.single.level, 0.5);
    expect(frames.single.actorId, 'pet');
  });

  test('stop() before any feed is a no-op and later feed still emits',
      () async {
    final controller = LipSyncController(
      actorId: 'pet',
      engine: _StubEngine(),
    );
    addTearDown(controller.dispose);

    final frames = <LipSyncRmsData>[];
    final sub = controller.frames.listen(frames.add);
    addTearDown(sub.cancel);

    controller.stop();
    await controller.feed(_FixedPcmSource(0.8));
    expect(frames, hasLength(1));
    expect(frames.single.level, 0.8);
    expect(frames.single.seq, 0);
  });
}
