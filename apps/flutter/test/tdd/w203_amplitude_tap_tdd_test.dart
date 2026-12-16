// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/amplitude_frame.dart';
import 'package:anima_control/speech/amplitude_tap.dart';
import 'package:anima_control/speech/pcm_source.dart';

AmplitudeTap _tap({
  required List<double> samples,
  AbortHandle? abort,
  int windowMs = 10,
}) =>
    AmplitudeTap(
      source: MemoryPcmSource(sampleRate: 1000, channels: 1, samples: samples),
      abort: abort ?? AbortHandle(),
      windowMs: windowMs,
    );

void main() {
  group('isDone (line 35)', () {
    test('is false before run and true after natural exhaustion', () async {
      final tap = _tap(samples: [0.5, 0.5]);
      expect(tap.isDone, isFalse);

      final frames = await tap.run().toList();

      expect(tap.isDone, isTrue);
      expect(frames, hasLength(2));
      expect(frames.first, isA<AmplitudeLevel>());
      expect((frames.first as AmplitudeLevel).level, closeTo(0.5, 1e-9));
      expect(frames.last, isA<AmplitudeDone>());
    });

    test('is false mid-stream, true once drain completes', () async {
      final controller = StreamController<double>();
      addTearDown(controller.close);
      final source = _GatedSource(controller.stream);
      final tap = AmplitudeTap(
        source: source,
        abort: AbortHandle(),
        windowMs: 10,
      );
      expect(tap.isDone, isFalse);

      final done = tap.run().toList();
      controller.add(0.25);
      await Future<void>.microtask(() {});
      expect(tap.isDone, isFalse);

      await controller.close();
      final frames = await done;
      expect(tap.isDone, isTrue);
      expect(frames.last, isA<AmplitudeDone>());
    });

    test('becomes true even when aborted (no Done emitted)', () async {
      final abort = AbortHandle()..abort();
      final tap = _tap(samples: [0.9, 0.9, 0.9], abort: abort);
      expect(tap.isDone, isFalse);

      final frames = await tap.run().toList();

      expect(tap.isDone, isTrue);
      expect(frames, isEmpty, reason: 'aborted tap emits no Done or levels');
    });

    test('is true after empty source drains', () async {
      final tap = _tap(samples: const []);
      expect(tap.isDone, isFalse);

      final frames = await tap.run().toList();

      expect(tap.isDone, isTrue);
      expect(frames, hasLength(1));
      expect(frames.single, isA<AmplitudeDone>());
    });
  });

  group('restart via run()', () {
    test('second run() after completion resets isDone and yields fresh frames',
        () async {
      final tap = _tap(samples: [0.5, 0.5]);
      final first = await tap.run().toList();
      expect(first.whereType<AmplitudeLevel>(), hasLength(1));
      expect((first.first as AmplitudeLevel).level, closeTo(0.5, 1e-9));
      expect(first.whereType<AmplitudeDone>(), hasLength(1));
      expect(tap.isDone, isTrue);

      final secondFuture = tap.run().toList();
      expect(tap.isDone, isFalse);
      final second = await secondFuture;

      expect(second, hasLength(2));
      expect(second.first, isA<AmplitudeLevel>());
      expect((second.first as AmplitudeLevel).level, closeTo(0.5, 1e-9));
      expect(second.last, isA<AmplitudeDone>());
      expect(tap.isDone, isTrue);
    });

    test('second run() after aborted drain still emits nothing while aborted',
        () async {
      final abort = AbortHandle()..abort();
      final tap = _tap(samples: [0.5, 0.5], abort: abort);

      await tap.run().toList();
      expect(tap.isDone, isTrue);

      final second = await tap.run().toList();
      expect(second, isEmpty);
      expect(tap.isDone, isTrue);
    });

    test('repeated runs each emit fresh levels and exactly one terminal Done',
        () async {
      final tap = _tap(samples: [1.0]);
      for (var i = 0; i < 3; i++) {
        final frames = await tap.run().toList();
        expect(frames.whereType<AmplitudeLevel>(), hasLength(1));
        expect(frames.whereType<AmplitudeDone>(), hasLength(1));
        expect(tap.isDone, isTrue);
      }
    });

    test('superseded run does not leak frames or flip isDone after restart',
        () async {
      final source = _MultiOpenSource();
      addTearDown(source.closeAll);
      final tap = AmplitudeTap(
        source: source,
        abort: AbortHandle(),
        windowMs: 10,
      );

      final run1Frames = <AmplitudeFrame>[];
      final run1Sub = tap.run().listen(run1Frames.add);
      addTearDown(run1Sub.cancel);
      await Future<void>.microtask(() {});
      expect(source.controllers, hasLength(1));
      final ctrl1 = source.controllers[0];

      // Start a second run while run 1 is still open; run 1 is superseded.
      final run2Frames = <AmplitudeFrame>[];
      final run2Done = Completer<void>();
      final run2Sub = tap.run().listen(
        run2Frames.add,
        onDone: () {
          if (!run2Done.isCompleted) run2Done.complete();
        },
      );
      addTearDown(run2Sub.cancel);
      await Future<void>.microtask(() {});
      expect(source.controllers, hasLength(2));
      final ctrl2 = source.controllers[1];

      // Closing or feeding the superseded run must not emit frames or flip isDone.
      ctrl1.add(0.9);
      await ctrl1.close();
      await Future<void>.delayed(Duration.zero);
      expect(run1Frames, isEmpty);
      expect(tap.isDone, isFalse);

      // Active run 2 yields its own levels and Done cleanly.
      ctrl2.add(0.4);
      await ctrl2.close();
      await run2Done.future;
      expect(run2Frames, hasLength(2));
      expect((run2Frames.first as AmplitudeLevel).level, closeTo(0.4, 1e-9));
      expect(run2Frames.last, isA<AmplitudeDone>());
      expect(tap.isDone, isTrue);
    });
  });

  group('StreamController-owned source', () {
    late StreamController<double> controller;
    late _OwnedSource source;
    late AmplitudeTap tap;

    setUp(() {
      controller = StreamController<double>();
      source = _OwnedSource(controller);
      tap = AmplitudeTap(source: source, abort: AbortHandle(), windowMs: 10);
      addTearDown(() async {
        if (!controller.isClosed) await controller.close();
      });
    });

    test('isDone false before close, true after close', () async {
      expect(tap.isDone, isFalse);
      final emitted = Completer<void>();
      final streamDone = Completer<void>();
      final sub = tap.run().listen(
        (_) {
          if (!emitted.isCompleted) emitted.complete();
        },
        onDone: () {
          if (!streamDone.isCompleted) streamDone.complete();
        },
      );
      addTearDown(sub.cancel);

      for (var i = 0; i < 10; i++) {
        source.addSample(0.5);
      }
      await emitted.future;
      expect(tap.isDone, isFalse, reason: 'source still open');

      await controller.close();
      await streamDone.future;
      expect(tap.isDone, isTrue);
    });

    test('normal samples forwarded in order as window RMS levels', () async {
      final levels = <double>[];
      final gotAll = Completer<void>();
      final sub = tap.run().listen((frame) {
        if (frame is AmplitudeLevel) {
          levels.add(frame.level);
          if (levels.length == 3 && !gotAll.isCompleted) gotAll.complete();
        }
      });
      addTearDown(sub.cancel);

      // Window 1 (10 samples): RMS 0.5; window 2: RMS 0.25; tail: 1 sample 1.0
      for (var i = 0; i < 10; i++) {
        source.addSample(0.5);
      }
      for (var i = 0; i < 10; i++) {
        source.addSample(-0.25);
      }
      source.addSample(1.0);
      await controller.close();
      await gotAll.future;
      expect(levels, hasLength(3));
      expect(levels[0], closeTo(0.5, 1e-9));
      expect(levels[1], closeTo(0.25, 1e-9));
      expect(levels[2], closeTo(1.0, 1e-9));
      expect(tap.isDone, isTrue);
    });

    test('add-after-done is a no-op: no throw, no further emit', () async {
      final frames = <AmplitudeFrame>[];
      final streamDone = Completer<void>();
      final sub = tap.run().listen(
            frames.add,
            onDone: () {
              if (!streamDone.isCompleted) streamDone.complete();
            },
          );
      addTearDown(sub.cancel);
      source.addSample(0.5);
      await controller.close();
      await streamDone.future;
      expect(tap.isDone, isTrue);
      final countAtDone = frames.length;

      // Raw StreamController.add after close throws StateError in Dart;
      // the owned source guards it, so adds after done are dropped.
      expect(() => source.addSample(0.9), returnsNormally);
      await Future<void>.microtask(() {});
      expect(frames, hasLength(countAtDone));
      expect(tap.isDone, isTrue);
    });
  });
}

/// Source wrapping a caller-owned controller; guarded add is a no-op
/// after close (raw `StreamController.add` would throw StateError).
class _OwnedSource implements PcmSource {
  _OwnedSource(this._controller);
  final StreamController<double> _controller;

  void addSample(double sample) {
    if (!_controller.isClosed) _controller.add(sample);
  }

  @override
  int get sampleRate => 1000;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => _controller.stream;
}

class _GatedSource implements PcmSource {
  _GatedSource(this._stream);
  final Stream<double> _stream;

  @override
  int get sampleRate => 1000;

  @override
  int get channels => 1;

  @override
  Stream<double> open() => _stream;
}

class _MultiOpenSource implements PcmSource {
  final List<StreamController<double>> controllers = <StreamController<double>>[];

  @override
  int get sampleRate => 1000;

  @override
  int get channels => 1;

  @override
  Stream<double> open() {
    final c = StreamController<double>();
    controllers.add(c);
    return c.stream;
  }

  Future<void> closeAll() async {
    for (final c in controllers) {
      if (!c.isClosed) await c.close();
    }
  }
}
