// SPDX-License-Identifier: MIT

// Deterministic coverage of the conversational-pacing core and its turn
// controller: TTFT deadline arm/fire/disarm/cancel, the chunk-invariant
// reasoning-category classifier, stale-generation guards, and the fillers
// resolution/parse seams. All timing is supplied by a fake clock; no real
// timers, audio, or daemon are involved.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/speech/pacing_decisions.dart';
import 'package:anima_control/features/speech/turn_pacing_controller.dart';
import 'package:anima_control/speech/pcm_source.dart';

ThinkingFiller _filler({
  String text = 'Let me think about that.',
  ThinkingFillerCategory category = ThinkingFillerCategory.analytical,
  bool enabled = true,
}) =>
    ThinkingFiller(text: text, category: category, enabled: enabled);

PacingPolicy _policy({
  bool enabled = true,
  double? armMinMs,
  double? armMaxMs,
  double kFast = 0.5,
  double maxFillersPerTurn = 3.0,
  double pacingIntervalMs = 15000.0,
  List<ThinkingFiller>? fillers,
  double maxFillerSynthesisBudgetMs = defaultFillerSynthesisBudgetMs,
  double maxSynthesisBudgetMs = defaultSynthesisBudgetMs,
}) =>
    PacingPolicy(
      enabled: enabled,
      armMinMs: armMinMs,
      armMaxMs: armMaxMs,
      kFast: kFast,
      maxFillersPerTurn: maxFillersPerTurn,
      pacingIntervalMs: pacingIntervalMs,
      fillers: fillers ?? <ThinkingFiller>[_filler()],
      maxFillerSynthesisBudgetMs: maxFillerSynthesisBudgetMs,
      maxSynthesisBudgetMs: maxSynthesisBudgetMs,
    );

/// Captures [TurnPacingController] timer scheduling without real timers.
/// Returns a far-future timer so `.cancel()` is type-correct but never fires;
/// tests drive callbacks manually via [fireAll]/[fireOne].
class _FakeClock {
  int now = 0;
  final List<void Function()> callbacks = <void Function()>[];
  int lastDelayMs = -1;

  Timer scheduleTimer(Duration duration, void Function() callback) {
    lastDelayMs = duration.inMilliseconds;
    callbacks.add(callback);
    return Timer.periodic(const Duration(days: 365 * 100), (_) {});
  }

  /// Fire every captured callback at [now], clearing the queue.
  void fireAll() {
    final pending = List<void Function()>.from(callbacks);
    callbacks.clear();
    for (final cb in pending) {
      cb();
    }
  }

  /// Fire the oldest captured callback at [now].
  void fireOne() {
    expect(callbacks, isNotEmpty);
    final cb = callbacks.removeAt(0);
    cb();
  }
}

Future<(List<int>, int)?> _synthesizeNull(String text) async => null;

Future<void> _playOk(List<int> pcm, int sampleRate, AbortHandle abort) async {}

TurnPacingController _controller(_FakeClock c,
        {PacingPolicy? policy,
        Future<(List<int>, int)?> Function(String)? synthesize,
        Future<void> Function(List<int>, int, AbortHandle)? play}) =>
    TurnPacingController(
      synthesize: synthesize ?? _synthesizeNull,
      play: play ?? _playOk,
      nowMs: () => c.now,
      scheduleTimer: c.scheduleTimer,
    );

void _startTurn(TurnPacingController ctrl, _FakeClock c,
    {PacingPolicy? policy,
    String? providerId,
    void Function()? onAnswerReady}) {
  ctrl.startTurn(
    policy: policy ?? _policy(),
    ttft: TtftWindow()..push(1000),
    providerId: providerId,
    voice: null,
    onAnswerReady: onAnswerReady,
  );
}

void main() {
  group('int60_pacing_decisions', () {
    test('TtftWindow keeps a bounded chronological ring and rejects bad samples', () {
      final w = TtftWindow.withCapacity(3);
      expect(w.push(100.0), isTrue);
      expect(w.push(200.0), isTrue);
      expect(w.push(300.0), isTrue);
      expect(w.push(400.0), isTrue); // drops 100
      expect(w.len, 3);
      expect(w.samples, <double>[200.0, 300.0, 400.0]);
      expect(w.percentile(0.9), 400.0);
      expect(w.percentile(0.5), 300.0);
      expect(w.push(double.nan), isFalse);
      expect(w.push(-1.0), isFalse);
      expect(w.push(double.infinity), isFalse);
      expect(w.len, 3);
      w.clear();
      expect(w.isEmpty, isTrue);
      expect(w.percentile(0.9), isNull);
    });

    test('calculateInitialDeadline: disabled policy, ultra-fast, empty, clamped', () {
      expect(
        calculateInitialDeadline(_policy(enabled: false), TtftWindow()),
        const InitialDeadline.disabled(),
      );

      // Ultra-fast provider: p90 at/below 700 ms skips the initial opportunity.
      final fast = TtftWindow.withCapacity(4)
        ..push(600)
        ..push(700)
        ..push(500)
        ..push(650);
      expect(
        calculateInitialDeadline(_policy(), fast),
        const InitialDeadline.disabled(),
      );
      // Ultra-fast turn disables the initial arm on the state machine.
      final utTurn = TurnPacing(_policy(), fast, 1000);
      expect(utTurn.deadline.isDisabled, isTrue);
      expect(utTurn.phase, PacingPhase.staging);
      expect(utTurn.nextEligibleAtMs, 1000 + 15000);

      // No samples: default deadline.
      expect(
        calculateInitialDeadline(_policy(), TtftWindow()),
        const InitialDeadline.afterMs(1800),
      );

      // Samples present: clamped into [armMinMs, armMaxMs].
      final samples = TtftWindow()..push(2000);
      final d = calculateInitialDeadline(
        _policy(armMinMs: 900, armMaxMs: 3500),
        samples,
      );
      expect(d.isDisabled, isFalse);
      expect(d.afterMs, greaterThanOrEqualTo(900));
      expect(d.afterMs, lessThanOrEqualTo(3500));
    });

    test('CategoryClassifier: positive lexicon, negation, chunk invariance', () {
      final policy = _policy();
      final c = CategoryClassifier(policy);

      final r1 = c.consume('The reasoning is logical and uses math to compute.');
      expect(r1.category, ThinkingFillerCategory.analytical);
      expect(r1.scores.analytical, greaterThan(0));
      expect(r1.matchedTokens, contains('reasoning'));

      // Negation within 3 tokens flips the sign. (Trailing punctuation keeps
      // the final word in the evaluable prefix.)
      final r2 = CategoryClassifier(policy).consume('not calculate.');
      expect(r2.category, ThinkingFillerCategory.generic);
      expect(r2.scores.analytical, lessThan(0));

      // Chunk invariance: a word split across chunks is only evaluable whole.
      final c2 = CategoryClassifier(policy);
      expect(c2.consume('calcu').category, ThinkingFillerCategory.generic);
      expect(c2.consume('late').category, ThinkingFillerCategory.generic);
      expect(c2.bufferedChars(), 9);
      final flushed = c2.flush();
      expect(flushed.category, ThinkingFillerCategory.analytical);
      expect(flushed.matchedTokens, contains('calculate'));
    });

    test('TurnPacing arm/fire/disarm/cancel state machine', () {
      final samples = TtftWindow()..push(1000);
      final turn = TurnPacing(_policy(), samples, 1000);

      expect(turn.phase, PacingPhase.staging);
      expect(turn.deadline.isDisabled, isFalse);

      // Not yet due: no initial arm.
      expect(turn.armOpportunity(1000, Opportunity.initial), isNull);
      expect(turn.attempts, 0);
      expect(turn.armedAttempt, isNull);

      // Due: arm the initial opportunity.
      final sel = turn.armOpportunity(2800, Opportunity.initial);
      expect(sel, isNotNull);
      expect(sel!.attempt, 1);
      expect(turn.phase, PacingPhase.fillerArmed);
      expect(turn.armedAttempt, 1);
      expect(turn.attempts, 1);
      expect(turn.committed, 1);

      // Re-arming while armed is refused.
      expect(turn.armOpportunity(2800, Opportunity.initial), isNull);
      expect(turn.attempts, 1);

      // fire: Armed -> Active.
      expect(turn.fire(2800), isTrue);
      expect(turn.phase, PacingPhase.fillerActive);
      expect(turn.spoken, 1);

      // fire again while active is refused.
      expect(turn.fire(2900), isFalse);

      // disarm after play: Active -> Staging, rearmed, next interval scheduled.
      expect(turn.disarm(4000), DisarmOutcome.rearmed);
      expect(turn.phase, PacingPhase.staging);
      expect(turn.nextEligibleAtMs, 4000 + 15000);

      // Interval arm works once eligible and initial already done.
      final intervalSel = turn.armOpportunity(20000, Opportunity.interval);
      expect(intervalSel, isNotNull);
      expect(intervalSel!.attempt, 2);
      expect(turn.attempts, 2);
    });

    test('TurnPacing onAnswer cancels an armed filler; cancel invalidates', () {
      final samples = TtftWindow()..push(1000);
      final turn = TurnPacing(_policy(), samples, 1000);

      turn.armOpportunity(2800, Opportunity.initial);
      expect(turn.phase, PacingPhase.fillerArmed);

      final outcome = turn.onAnswer(3000);
      expect(outcome, const CancelOutcome(CancelReason.answerArrived, 1));
      expect(turn.phase, PacingPhase.answerReady);
      expect(turn.isClosed, isTrue);

      // cancel on a fresh armed turn.
      final turn2 = TurnPacing(_policy(), samples, 1000);
      turn2.armOpportunity(2800, Opportunity.initial);
      final cancelled = turn2.cancel(CancelReason.inferenceError, 3500);
      expect(cancelled, const CancelOutcome(CancelReason.inferenceError, 1));
      expect(turn2.phase, PacingPhase.settled);
      expect(turn2.isClosed, isTrue);
    });

    test('startTurn gates: disabled policy, missing provider, no fillers', () {
      final c = _FakeClock();
      const String? providerIdNull = null;
      final disabled = _controller(c, policy: _policy(enabled: false));
      _startTurn(disabled, c, policy: _policy(enabled: false));
      expect(disabled.hasActiveTurn, isFalse);
      expect(c.callbacks, isEmpty);

      final noProvider = _controller(c);
      _startTurn(noProvider, c, providerId: providerIdNull);
      expect(noProvider.hasActiveTurn, isFalse);

      final noFillers = _controller(c, policy: _policy(fillers: const <ThinkingFiller>[]));
      _startTurn(noFillers, c, policy: _policy(fillers: const <ThinkingFiller>[]));
      expect(noFillers.hasActiveTurn, isFalse);
    });

    test('startTurn schedules the initial arm at t0 + deadline', () async {
      final c = _FakeClock();
      var answerReleased = false;
      final ctrl = _controller(c);
      _startTurn(ctrl, c, providerId: 'provider', onAnswerReady: () => answerReleased = true);
      expect(ctrl.hasActiveTurn, isTrue);
      expect(c.callbacks.length, 1);
      // Default deadline from 1000 ms sample = 1800 ms (mu-ish clamped).
      expect(c.lastDelayMs, greaterThan(0));
      expect(c.lastDelayMs, lessThanOrEqualTo(3500));

      c.now = 1000 + c.lastDelayMs;
      c.fireOne();
      // Synthesis returns null -> settle, answer released (runs on a microtask).
      await Future<void>.delayed(Duration.zero);
      expect(answerReleased, isTrue);
      expect(ctrl.fillerPlaying, isFalse);
    });

    test('stale generation callbacks are ignored after a new turn', () async {
      final c = _FakeClock();
      final ctrl = _controller(c);
      _startTurn(ctrl, c, providerId: 'provider');
      final gen1Callback = c.callbacks.removeAt(0);

      // A second turn supersedes the first on the same controller.
      _startTurn(ctrl, c, providerId: 'provider');
      expect(ctrl.hasActiveTurn, isTrue);
      expect(c.callbacks.length, 1);

      // Firing the stale generation-1 callback is a no-op.
      c.now = 5000;
      gen1Callback();
      expect(ctrl.fillerPlaying, isFalse);
    });

    test('cancelTurn releases the deferred answer', () {
      final c = _FakeClock();
      var released = false;
      final ctrl = _controller(c);
      _startTurn(ctrl, c, providerId: 'provider', onAnswerReady: () => released = true);
      expect(released, isFalse);

      ctrl.cancelTurn(releaseAnswer: true);
      expect(released, isTrue);
      expect(ctrl.hasActiveTurn, isFalse);
      expect(ctrl.fillerPlaying, isFalse);
    });

    test('resolveFillerText: index, category, generic fallback', () {
      const generic = ThinkingFillerCategory.generic;
      final fillers = <ThinkingFiller>[
        _filler(text: 'alpha', category: generic, enabled: true),
        _filler(text: 'beta', category: ThinkingFillerCategory.emotional, enabled: true),
        _filler(text: 'gamma', category: ThinkingFillerCategory.memory, enabled: false),
      ];

      // Selection index preferred when enabled and matching category.
      expect(
        resolveFillerText(
          fillers,
          const FillerSelection(
            attempt: 1,
            category: generic,
            fillerIndex: 0,
            maxPrepareMs: 3200,
            maxAsideMs: 3200,
          ),
        ),
        'alpha',
      );

      // Index disabled / mismatched -> fall back to selection category.
      expect(
        resolveFillerText(
          fillers,
          const FillerSelection(
            attempt: 1,
            category: ThinkingFillerCategory.emotional,
            fillerIndex: 0,
            maxPrepareMs: 3200,
            maxAsideMs: 3200,
          ),
        ),
        'beta',
      );

      // No category match -> generic -> any remaining enabled filler.
      expect(
        resolveFillerText(
          fillers,
          const FillerSelection(
            attempt: 1,
            category: ThinkingFillerCategory.memory,
            fillerIndex: 2,
            maxPrepareMs: 3200,
            maxAsideMs: 3200,
          ),
        ),
        'alpha',
      );

      // All disabled -> null.
      expect(
        resolveFillerText(
          <ThinkingFiller>[_filler(enabled: false)],
          const FillerSelection(
            attempt: 1,
            category: generic,
            fillerIndex: 0,
            maxPrepareMs: 3200,
            maxAsideMs: 3200,
          ),
        ),
        isNull,
      );
    });

    test('parsePacingConfig enables pacing from card + speech settings', () {
      final parsed = parsePacingConfig(
        <String, dynamic>{
          'data': <String, dynamic>{
            'extensions': <String, dynamic>{
              'airi': <String, dynamic>{
                'acting': <String, dynamic>{
                  'pacing': <String, dynamic>{
                    'enabled': true,
                    'armMinMs': 1200,
                    'armMaxMs': 3000,
                    'fillers': <dynamic>[
                      <String, dynamic>{
                        'text': 'Let me think',
                        'category': 'analytical',
                        'enabled': true,
                      },
                    ],
                  },
                },
              },
            },
          },
        },
        <String, dynamic>{
          'activeProvider': 'provider-a',
          'voice': 'voice-1',
          'activeModel': 'model-1',
        },
      );
      expect(parsed.policy.enabled, isTrue);
      expect(parsed.policy.armMinMs, 1200);
      expect(parsed.policy.armMaxMs, 3000);
      expect(parsed.providerId, 'provider-a');
      expect(parsed.voice, 'voice-1');
      expect(parsed.model, 'model-1');
      expect(parsed.policy.fillers, hasLength(1));
      expect(parsed.policy.fillers!.first.category, ThinkingFillerCategory.analytical);

      // Missing config degrades to disabled defaults.
      final empty = parsePacingConfig(null, null);
      expect(empty.policy.enabled, isFalse);
      expect(empty.providerId, isNull);
    });
  });
}
