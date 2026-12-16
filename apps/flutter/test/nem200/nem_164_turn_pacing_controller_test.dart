// SPDX-License-Identifier: MIT
//
// TurnPacingController edge-case sweep (nem_164): generation staleness across
// superseding turns, TTFT deadline (initial vs interval, ultra-fast disabled),
// arm/fire/disarm/cancel, answer release, prepare/playback failure settle,
// and dispose. Every path is offline and deterministic: `nowMs` and
// `scheduleTimer` are injected so no wall-clock timer ever fires; scheduled
// callbacks are invoked manually through `fireLast`, followed by `_drain()` to
// let the controller's unawaited prepare/play chains run to completion.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/speech/pacing_decisions.dart';
import 'package:anima_control/features/speech/turn_pacing_controller.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

Future<void> _drain([int turns = 60]) async {
  for (var i = 0; i < turns; i++) {
    await _pump();
  }
}

PacingPolicy _policy({
  bool enabled = true,
  List<ThinkingFiller>? fillers,
  double? armMinMs,
  double? armMaxMs,
}) =>
    PacingPolicy(
      enabled: enabled,
      fillers: fillers ??
          <ThinkingFiller>[
            const ThinkingFiller(
              text: 'Let me think',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
          ],
      maxFillersPerTurn: 3,
      pacingIntervalMs: 15000,
      armMinMs: armMinMs,
      armMaxMs: armMaxMs,
    );

TtftWindow _window(List<double> samples) {
  final w = TtftWindow();
  for (final s in samples) {
    w.push(s);
  }
  return w;
}

class _Harness {
  int now = 10000;
  int releaseCalls = 0;
  final List<(Duration, void Function())> scheduled =
      <(Duration, void Function())>[];
  final List<String> synthesized = <String>[];
  final List<List<int>> played = <List<int>>[];
  Completer<void>? playCompleter;
  bool synthThrows = false;
  bool playReturnsFalse = false;
  bool synthesizeReturnsNull = false;

  TurnPacingController create({
    required PacingPolicy policy,
    required TtftWindow ttft,
    required String? providerId,
    String? voice,
    Duration maxPlaybackDuration = defaultFillerPlaybackTimeout,
  }) {
    return TurnPacingController(
      synthesize: (text) async {
        synthesized.add(text);
        if (synthThrows) {
          throw StateError('synth boom');
        }
        if (synthesizeReturnsNull) {
          return null;
        }
        return (const <int>[1, 2, 3], 24000);
      },
      play: (pcm, rate, abort) async {
        played.add(List<int>.from(pcm));
        if (playReturnsFalse) {
          throw StateError('play boom');
        }
        if (playCompleter != null) {
          await playCompleter!.future;
        }
        return;
      },
      nowMs: () => now,
      scheduleTimer: (duration, callback) {
        scheduled.add((duration, callback));
        return Timer(const Duration(days: 365), callback);
      },
      maxPlaybackDuration: maxPlaybackDuration,
    )
      ..startTurn(
        policy: policy,
        ttft: ttft,
        providerId: providerId,
        voice: voice,
        onAnswerReady: () => releaseCalls++,
      );
  }

  void fireLast() {
    scheduled.last.$2();
  }
}

void main() {
  group('TurnPacingController gates (startTurn)', () {
    test('disabled policy, missing provider, and filler-less policy yield no turn', () {
      final h = _Harness();
      final ctrl = h.create(
        policy: const PacingPolicy(enabled: false, fillers: <ThinkingFiller>[]),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      expect(ctrl.hasActiveTurn, isFalse);
      expect(ctrl.fillerPlaying, isFalse);
      expect(h.releaseCalls, 0);

      final h2 = _Harness();
      final c2 = h2.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: null,
        voice: null,
      );
      expect(c2.hasActiveTurn, isFalse);

      final h3 = _Harness();
      final c3 = h3.create(
        policy: _policy(fillers: const <ThinkingFiller>[
          ThinkingFiller(text: '', enabled: true),
        ]),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      expect(c3.hasActiveTurn, isFalse);
      expect(h3.releaseCalls, 0);
    });
  });

  group('TTFT deadline behavior', () {
    test('no TTFT samples -> default 1800 ms initial deadline; arm fires at deadline', () async {
      final h = _Harness();
      final ctrl = h.create(
        policy: _policy(),
        ttft: _window(<double>[]),
        providerId: 'p',
        voice: null,
      );
      expect(ctrl.hasActiveTurn, isTrue);
      expect(h.scheduled, hasLength(1));
      expect(h.scheduled.first.$1, const Duration(milliseconds: 1800));

      h.now = 10000 + 1800;
      h.fireLast();
      await _drain();
      expect(h.synthesized, <String>['Let me think']);
      expect(h.played, <List<int>>[[1, 2, 3]]);

      ctrl.cancelTurn();
      expect(h.releaseCalls, 1);
      expect(ctrl.hasActiveTurn, isFalse);
    });

    test('ultra-fast p90 <= 700 ms disables the initial deadline -> interval only', () async {
      final h = _Harness();
      final ctrl = h.create(
        policy: _policy(),
        ttft: _window(<double>[500.0, 600.0, 700.0]),
        providerId: 'p',
        voice: null,
      );
      expect(ctrl.hasActiveTurn, isTrue);
      expect(h.scheduled, hasLength(1));
      expect(h.scheduled.first.$1, const Duration(milliseconds: 15000));

      h.now = 10000 + 15000;
      h.fireLast();
      await _drain();
      expect(h.synthesized, <String>['Let me think']);
      expect(h.played, <List<int>>[[1, 2, 3]]);

      ctrl.cancelTurn();
      expect(h.releaseCalls, 1);
    });

    test('recorded TTFT samples calibrate the deadline below and above default', () {
      // Single 1000 ms sample -> deadline 1000 ms.
      final h = _Harness();
      h.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      expect(h.scheduled.first.$1, const Duration(milliseconds: 1000));

      // p90=800 > 700 (not ultra-fast), computed deadline 800 clamps up to
      // armMinMs (900 default).
      final h2 = _Harness();
      h2.create(
        policy: _policy(),
        ttft: _window(<double>[800.0]),
        providerId: 'p',
        voice: null,
      );
      expect(h2.scheduled.first.$1, const Duration(milliseconds: 900));

      // Explicit armMinMs/armMaxMs clamp the calibrated deadline.
      final h3 = _Harness();
      h3.create(
        policy: _policy(armMinMs: 2000.0, armMaxMs: 3000.0),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      expect(h3.scheduled.first.$1, const Duration(milliseconds: 2000));

      final h4 = _Harness();
      h4.create(
        policy: _policy(armMinMs: 2000.0, armMaxMs: 3000.0),
        ttft: _window(<double>[5000.0]),
        providerId: 'p',
        voice: null,
      );
      expect(h4.scheduled.first.$1, const Duration(milliseconds: 3000));
    });
  });

  group('answer release on arm/answer/cancel', () {
    test('onAnswer while armed aborts the filler and releases the answer once', () async {
      final h = _Harness();
      final synthCompleter = Completer<(List<int>, int)?>();
      final ctrl = TurnPacingController(
        synthesize: (_) async => synthCompleter.future,
        play: (_, __, ___) async {},
        nowMs: () => h.now,
        scheduleTimer: (d, cb) {
          h.scheduled.add((d, cb));
          return Timer(const Duration(days: 365), cb);
        },
      )
        ..startTurn(
          policy: _policy(),
          ttft: _window(<double>[1000.0]),
          providerId: 'p',
          voice: null,
          onAnswerReady: () => h.releaseCalls++,
        );
      h.now = 10000 + 1000;
      h.fireLast(); // arm -> fillerArmed, synthesis pending (not played)
      expect(ctrl.hasActiveTurn, isTrue);

      ctrl.onAnswer();
      expect(h.releaseCalls, 1);
      expect(ctrl.hasActiveTurn, isTrue); // settled but not cleared yet
      // Idempotent: second onAnswer does not release again.
      ctrl.onAnswer();
      expect(h.releaseCalls, 1);

      // Completing the stale synthesis must not revive or play the turn.
      synthCompleter.complete((const <int>[5, 5], 24000));
      await _drain();
      expect(h.played, isEmpty);
    });

    test('cancelTurn releases the answer and invalidates the turn', () {
      final h = _Harness();
      final ctrl = h.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      h.now = 10000 + 1000;
      h.fireLast(); // armed
      expect(ctrl.hasActiveTurn, isTrue);

      ctrl.cancelTurn();
      expect(h.releaseCalls, 1);
      expect(ctrl.hasActiveTurn, isFalse);
      expect(ctrl.fillerPlaying, isFalse);

      // releaseAnswer:false defers and suppresses the release on a fresh turn.
      final h2 = _Harness();
      final c2 = h2.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      h2.now = 10000 + 1000;
      h2.fireLast(); // armed
      c2.cancelTurn(releaseAnswer: false);
      expect(h2.releaseCalls, 0);
      expect(c2.hasActiveTurn, isFalse);
    });
  });

  group('generation staleness across superseding turns', () {
    test('a superseding startTurn invalidates an in-flight preparation of the previous turn', () async {
      final h = _Harness();
      final synthCompleter = Completer<(List<int>, int)?>();
      final c1 = TurnPacingController(
        synthesize: (_) async => synthCompleter.future,
        play: (_, __, ___) async {},
        nowMs: () => h.now,
        scheduleTimer: (d, cb) {
          h.scheduled.add((d, cb));
          return Timer(const Duration(days: 365), cb);
        },
      )
        ..startTurn(
          policy: _policy(),
          ttft: _window(<double>[1000.0]),
          providerId: 'p',
          voice: null,
          onAnswerReady: () => h.releaseCalls++,
        );
      h.now = 10000 + 1000;
      h.fireLast(); // gen 1: arm -> _prepareAndPlay -> synthesize (pending)

      // Supersede with a new turn on the same controller: gen 2 cancels gen 1.
      c1.startTurn(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
        onAnswerReady: () => h.releaseCalls++,
      );
      expect(c1.hasActiveTurn, isTrue);
      expect(h.releaseCalls, 1); // previous turn's answer released on cancel

      // Complete the stale gen-1 synthesis: it must not play or fire.
      synthCompleter.complete((const <int>[5, 5], 24000));
      await _drain();
      expect(h.played, isEmpty);
      expect(c1.hasActiveTurn, isTrue);
    });

    test('startTurn cancels the previous playing turn and resets playing state', () async {
      final h = _Harness();
      h.playCompleter = Completer<void>(); // hold playback open
      final ctrl = h.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      h.now = 10000 + 1000;
      h.fireLast(); // armed -> fire -> play (suspended)
      await _drain();
      expect(ctrl.fillerPlaying, isTrue);

      // Supersede on the same controller: cancels the playing turn.
      ctrl.startTurn(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
        onAnswerReady: () => h.releaseCalls++,
      );
      expect(ctrl.fillerPlaying, isFalse);
      expect(ctrl.hasActiveTurn, isTrue);
      expect(h.releaseCalls, 1);
      h.playCompleter!.complete(); // unblock the old play future
      await _drain();
    });
  });

  group('prepare and playback failure settle the turn', () {
    test('synthesis returning null, synthesis throwing, or playback failing settles and releases the answer', () async {
      final hNull = _Harness()..synthesizeReturnsNull = true;
      final ctrlNull = hNull.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      hNull.now = 10000 + 1000;
      hNull.fireLast();
      await _drain();
      expect(hNull.releaseCalls, 1);
      expect(ctrlNull.fillerPlaying, isFalse);

      final hThrow = _Harness()..synthThrows = true;
      final ctrlThrow = hThrow.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      hThrow.now = 10000 + 1000;
      hThrow.fireLast();
      await _drain();
      expect(hThrow.releaseCalls, 1);
      expect(ctrlThrow.fillerPlaying, isFalse);

      final hFalse = _Harness()..playReturnsFalse = true;
      final ctrlFalse = hFalse.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      hFalse.now = 10000 + 1000;
      hFalse.fireLast();
      await _drain();
      expect(hFalse.releaseCalls, 1);
      expect(ctrlFalse.fillerPlaying, isFalse);
    });
  });

  group('dispose', () {
    test('dispose disarms everything, suppresses callbacks, and startTurn after dispose resets state', () async {
      final h = _Harness();
      h.playCompleter = Completer<void>();
      final ctrl = h.create(
        policy: _policy(),
        ttft: _window(<double>[1000.0]),
        providerId: 'p',
        voice: null,
      );
      h.now = 10000 + 1000;
      h.fireLast(); // armed -> fire -> play (suspended)
      await _drain();
      expect(ctrl.fillerPlaying, isTrue);
      expect(ctrl.hasActiveTurn, isTrue);

      ctrl.dispose();
      expect(ctrl.hasActiveTurn, isFalse);
      expect(ctrl.fillerPlaying, isFalse);

      // No callback fires after dispose: fire the pending timer callbacks.
      h.fireLast();
      h.fireLast();
      expect(h.releaseCalls, 0);
      expect(ctrl.hasActiveTurn, isFalse);

      h.playCompleter!.complete();

      // startTurn after dispose resets state and works normally.
      final c2 = TurnPacingController(
        synthesize: (_) async => (const <int>[7], 24000),
        play: (_, __, ___) async {},
        nowMs: () => h.now,
        scheduleTimer: (d, cb) {
          h.scheduled.add((d, cb));
          return Timer(const Duration(days: 365), cb);
        },
      )
        ..startTurn(
          policy: _policy(),
          ttft: _window(<double>[2000.0]),
          providerId: 'p',
          voice: null,
          onAnswerReady: () => h.releaseCalls++,
        );
      expect(c2.hasActiveTurn, isTrue);
      expect(h.scheduled.last.$1, const Duration(milliseconds: 2000));
    });
  });
}
