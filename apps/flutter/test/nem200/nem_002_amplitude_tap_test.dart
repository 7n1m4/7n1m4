// SPDX-License-Identifier: MIT

// Deterministic unit tests for the edge cases of AmplitudeTap (the Dart
// mirror of crates/anima-speech/src/tap.rs). Only its public API is used:
// the constructor (source / abort / windowMs), the isDone getter and run().
// Windowing, squaring, clamping and termination all live in the tap itself.

import 'dart:async';
import 'dart:math' as math;

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/amplitude_frame.dart';
import 'package:anima_control/speech/amplitude_tap.dart';
import 'package:anima_control/speech/pcm_source.dart';

List<double> _levels(List<AmplitudeFrame> frames) => frames
    .whereType<AmplitudeLevel>()
    .map((frame) => frame.level)
    .toList();

/// Samples per window for `sampleRate` / `windowMs` per the tap's formula,
/// so expectations are stated in terms of the documented window rather than
/// a hard-coded magic number.
int _windowSamples(int sampleRate, int windowMs) => math.max(
      1,
      sampleRate * math.max(windowMs, 5) ~/ 1000,
    );

AmplitudeTap _tap({
  required List<double> samples,
  int sampleRate = 1000,
  int windowMs = 10,
  AbortHandle? abort,
}) =>
    AmplitudeTap(
      source: MemoryPcmSource(
        sampleRate: sampleRate,
        channels: 1,
        samples: samples,
      ),
      abort: abort ?? AbortHandle(),
      windowMs: windowMs,
    );

/// One controller per `open()`, so a superseded run and a fresh run cannot
/// observe each other's samples.
class _PerOpenSource implements PcmSource {
  _PerOpenSource(this.rate);

  final int rate;
  final List<StreamController<double>> _opens = <StreamController<double>>[];

  @override
  int get channels => 1;

  @override
  int get sampleRate => rate;

  @override
  Stream<double> open() {
    final controller = StreamController<double>();
    _opens.add(controller);
    return controller.stream;
  }

  StreamController<double> controllerAt(int index) => _opens[index];

  /// The most recently opened stream, so a test only needs to wait for the
  /// run it just started to reach `open()`.
  StreamController<double> get latestController => _opens.last;

  /// Closes every opened stream so in-flight runs terminate cleanly.
  Future<void> finishAll() async {
    for (final controller in _opens) {
      if (!controller.isClosed) await controller.close();
    }
  }
}

/// Source the test drives sample by sample so an abort can land mid-stream.
class _ManualSource implements PcmSource {
  _ManualSource(this.rate);

  final int rate;
  final StreamController<double> _controller = StreamController<double>();

  @override
  int get channels => 1;

  @override
  int get sampleRate => rate;

  @override
  Stream<double> open() => _controller.stream;

  void push(double sample) {
    if (!_controller.isClosed) _controller.add(sample);
  }

  Future<void> finish() => _controller.close();
}

void main() {
  group('silent PCM', () {
    test('emits 0.0 per window with finite values and one Done', () async {
      const sampleRate = 1000;
      const windowMs = 50;
      final windowSamples = _windowSamples(sampleRate, windowMs);
      final tap = _tap(
        samples: List<double>.filled(windowSamples * 3, 0.0),
        sampleRate: sampleRate,
        windowMs: windowMs,
      );

      final frames = await tap.run().toList();

      // Silence must be emitted as real frames, not dropped as "empty".
      expect(_levels(frames), hasLength(3));
      for (final level in _levels(frames)) {
        expect(level.isFinite, isTrue);
        expect(level, 0.0);
      }
      expect(frames.last, isA<AmplitudeDone>());
      expect(frames.whereType<AmplitudeDone>(), hasLength(1));
      expect(tap.isDone, isTrue);
    });
  });

  group('loud PCM', () {
    test('full-scale audio clamps at exactly 1.0 and ignores signs', () async {
      const sampleRate = 1000;
      const windowMs = 10;
      final windowSamples = _windowSamples(sampleRate, windowMs);
      // Windows 0 and 1 are full scale with both polarities; window 2 mixes
      // 1/sqrt(2) and -1/sqrt(2) so a mean-of-samples implementation would
      // return 0.0 instead of the correct RMS.
      final samples = <double>[
        ...List<double>.filled(windowSamples, 1.0),
        ...List<double>.filled(windowSamples, -1.0),
        for (var i = 0; i < windowSamples; i++)
          i.isEven ? 1 / math.sqrt(2) : -1 / math.sqrt(2),
      ];
      expect(samples.length, windowSamples * 3);
      final frames = await _tap(
        samples: samples,
        sampleRate: sampleRate,
        windowMs: windowMs,
      ).run().toList();

      expect(_levels(frames), hasLength(3));
      expect(_levels(frames).sublist(0, 2), <double>[1.0, 1.0]);
      expect(_levels(frames).last, closeTo(1 / math.sqrt(2), 1e-12));
      for (final level in _levels(frames)) {
        expect(level.isFinite, isTrue);
        expect(level, inInclusiveRange(0.0, 1.0));
      }
      expect(frames.last, isA<AmplitudeDone>());
      expect(frames.whereType<AmplitudeDone>(), hasLength(1));
    });
  });

  group('empty and odd buffers', () {
    test('empty emits only Done; odd tail flushes exactly once', () async {
      // Empty buffer: no levels, a single terminal frame, done.
      final emptyTap = _tap(samples: const <double>[]);
      final emptyFrames = await emptyTap.run().toList();
      expect(emptyFrames, hasLength(1));
      expect(emptyFrames.single, isA<AmplitudeDone>());
      expect(_levels(emptyFrames), isEmpty);
      expect(emptyTap.isDone, isTrue);

      // 13 samples at 1000 Hz / 10 ms (10 per window): one full window of
      // 0.5 plus a 3-sample tail, which must be flushed over its real length
      // rather than zero-padded into a full window.
      const sampleRate = 1000;
      const windowMs = 10;
      final windowSamples = _windowSamples(sampleRate, windowMs);
      final oddSamples = <double>[
        ...List<double>.filled(windowSamples, 0.5),
        1.0,
        -1.0,
        0.0,
      ];
      final frames = await _tap(
        samples: oddSamples,
        sampleRate: sampleRate,
        windowMs: windowMs,
      ).run().toList();

      expect(_levels(frames), hasLength(2));
      expect(_levels(frames).first, closeTo(0.5, 1e-12));
      expect(_levels(frames).last, closeTo(math.sqrt(2 / 3), 1e-12));
      expect(frames.last, isA<AmplitudeDone>());
      expect(frames.whereType<AmplitudeDone>(), hasLength(1));

      // Exact multiple of the window: no trailing zero frame.
      final exactFrames = await _tap(
        samples: List<double>.filled(windowSamples * 2, 0.25),
        sampleRate: sampleRate,
        windowMs: windowMs,
      ).run().toList();
      expect(_levels(exactFrames), <double>[0.25, 0.25]);
      expect(exactFrames.last, isA<AmplitudeDone>());
    });
  });

  group('finite RMS bounds', () {
    test('every level is finite and within [0, 1] on a deterministic sweep',
        () async {
      const sampleRate = 1000;
      const windowMs = 50;
      final windowSamples = _windowSamples(sampleRate, windowMs);

      final samples = <double>[];
      // First window pinned to full scale so the clamp boundary is exercised.
      for (var i = 0; i < windowSamples; i++) {
        samples.add(i.isEven ? 1.0 : -1.0);
      }
      // Remaining samples from a deterministic LCG over [-1, 1], including
      // near-zero and near-full-scale values, so no platform RNG is involved.
      var state = 0x12345678;
      for (var i = 0; i < 37; i++) {
        state = (state * 1103515245 + 12345) & 0x7fff_ffff;
        samples.add((state % 2001) / 1000.0 - 1.0);
      }
      expect(samples.length, windowSamples + 37);

      final frames = await _tap(
        samples: samples,
        sampleRate: sampleRate,
        windowMs: windowMs,
      ).run().toList();

      final expectedFrames =
          (samples.length + windowSamples - 1) ~/ windowSamples;
      expect(_levels(frames), hasLength(expectedFrames));
      expect(frames.last, isA<AmplitudeDone>());
      expect(frames.whereType<AmplitudeDone>(), hasLength(1));
      expect(_levels(frames).first, closeTo(1.0, 1e-12));
      for (final level in _levels(frames)) {
        expect(level.isFinite, isTrue);
        expect(level, inInclusiveRange(0.0, 1.0));
      }
    });
  });

  group('reset and close lifecycle', () {
    test('re-run resets isDone and supersedes the earlier generation',
        () async {
      const sampleRate = 1000;
      const windowMs = 10;
      final windowSamples = _windowSamples(sampleRate, windowMs);
      final source = _PerOpenSource(sampleRate);
      final tap = AmplitudeTap(
        source: source,
        abort: AbortHandle(),
        windowMs: windowMs,
      );

      // Start two runs back to back with live subscriptions, so the second
      // one supersedes the first while both are still in flight.
      final staleFrames = <AmplitudeFrame>[];
      final freshFrames = <AmplitudeFrame>[];
      final staleSub = tap.run().listen(staleFrames.add);
      final freshSub = tap.run().listen(freshFrames.add);
      await pumpEventQueue();
      expect(tap.isDone, isFalse);

      for (final sample in List<double>.filled(windowSamples, 1.0)) {
        source.latestController.add(sample);
      }
      await source.finishAll();

      // The superseded generation must not emit frames or a Done frame.
      await pumpEventQueue();
      expect(staleFrames, isEmpty);
      expect(_levels(freshFrames), hasLength(1));
      expect(_levels(freshFrames).single, closeTo(1.0, 1e-12));
      expect(freshFrames.last, isA<AmplitudeDone>());
      expect(tap.isDone, isTrue);
      staleSub.cancel();
      freshSub.cancel();

      // A run after natural completion starts a new generation: isDone clears
      // and that run gets its own terminal frame.
      final thirdFrames = <AmplitudeFrame>[];
      final thirdSub = tap.run().listen(thirdFrames.add);
      await pumpEventQueue();
      expect(tap.isDone, isFalse);
      await source.finishAll();
      await pumpEventQueue();
      expect(thirdFrames, hasLength(1));
      expect(thirdFrames.single, isA<AmplitudeDone>());
      expect(tap.isDone, isTrue);
      thirdSub.cancel();
    });

    test('abort mid-window drops the partial tail and suppresses Done',
        () async {
      final abort = AbortHandle();
      final source = _ManualSource(1000);
      final tap = AmplitudeTap(
        source: source,
        abort: abort,
        windowMs: 5, // 5 samples per window at 1000 Hz
      );
      final frames = <AmplitudeFrame>[];
      final completed = Completer<void>();
      final subscription =
          tap.run().listen(frames.add, onDone: () => completed.complete());

      for (var i = 0; i < 5; i++) {
        source.push(1.0); // fills one window -> exactly one level
      }
      await pumpEventQueue();

      abort.abort();
      for (var i = 0; i < 5; i++) {
        source.push(1.0); // must not emit any frame after the abort
      }
      await source.finish();
      await completed.future;
      subscription.cancel();

      expect(frames, hasLength(1));
      expect(frames.single, isA<AmplitudeLevel>());
      expect((frames.single as AmplitudeLevel).level, closeTo(1.0, 1e-12));
      expect(frames.whereType<AmplitudeDone>(), isEmpty);
      // Terminal reached (Done suppressed), so isDone still flips.
      expect(tap.isDone, isTrue);

      // Aborting before any sample emits nothing at all.
      final preAborted = await _tap(
        samples: List<double>.filled(10, 1.0),
        abort: AbortHandle()..abort(),
      ).run().toList();
      expect(preAborted, isEmpty);
    });
  });
}