// SPDX-License-Identifier: MIT

// L27 TDD coverage for pacing_decisions.dart uncovered lines/branches:
// InitialDeadline/CategoryScores/ClassificationResult/CancelOutcome/
// FillerSelection equality+hash+toString, generic CategoryScores ops,
// _sameStrings mismatches, disabled-policy TurnPacing, armedAttempt /
// lastTransitionMs getters, resetEvidence, interval-before-initial guard,
// and non-generic -> generic filler fallback.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/speech/pacing_decisions.dart';

TtftWindow window(List<double> samples) {
  final ring = TtftWindow();
  for (final s in samples) {
    expect(ring.push(s), isTrue, reason: '$s');
  }
  return ring;
}

PacingPolicy policy({
  bool enabled = true,
  double? maxFillers = 3,
  List<ThinkingFiller>? fillers,
  double? pacingIntervalMs,
}) =>
    PacingPolicy(
      enabled: enabled,
      maxFillersPerTurn: maxFillers,
      pacingIntervalMs: pacingIntervalMs,
      fillers:
          fillers ??
          const <ThinkingFiller>[
            ThinkingFiller(
              text: 'generic',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'analytical',
              category: ThinkingFillerCategory.analytical,
              enabled: true,
            ),
            ThinkingFiller(
              text: 'memory',
              category: ThinkingFillerCategory.memory,
              enabled: true,
            ),
          ],
    );

int dueMs(TurnPacing turn) {
  final delay = turn.deadline.afterMs;
  expect(delay, isNotNull, reason: 'expected armed deadline');
  return turn.t0Ms + delay!;
}

void main() {
  group('InitialDeadline equality, hashCode, toString (177-187)', () {
    test('disabled equals disabled, hashes match, toString exact', () {
      const a = InitialDeadline.disabled();
      const b = InitialDeadline.disabled();
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(a.isDisabled, isTrue);
      expect(a.afterMs, isNull);
      expect(a.toString(), 'InitialDeadline.disabled');
    });

    test('afterMs equality/hash/toString; inequality by value and type', () {
      const a = InitialDeadline.afterMs(1800);
      const b = InitialDeadline.afterMs(1800);
      const c = InitialDeadline.afterMs(900);
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(a == c, isFalse);
      expect(a == const InitialDeadline.disabled(), isFalse);
      expect((a as Object) == 'InitialDeadline.afterMs(1800)', isFalse);
      expect(a.isDisabled, isFalse);
      expect(a.afterMs, 1800);
      expect(a.toString(), 'InitialDeadline.afterMs(1800)');
    });
  });

  group('CategoryScores generic get/add and equality (288,317,325-329)', () {
    test('get(generic) is always 0 regardless of other scores', () {
      const scores = CategoryScores(
        analytical: 5,
        memory: -2,
        emotional: 3,
        uncertain: 1,
      );
      expect(scores.get(ThinkingFillerCategory.generic), 0);
      expect(scores.get(ThinkingFillerCategory.analytical), 5);
      expect(scores.get(ThinkingFillerCategory.memory), -2);
      expect(scores.get(ThinkingFillerCategory.emotional), 3);
      expect(scores.get(ThinkingFillerCategory.uncertain), 1);
      expect(const CategoryScores().get(ThinkingFillerCategory.generic), 0);
    });

    test('add(generic, delta) returns the identical instance unchanged', () {
      const scores = CategoryScores(analytical: 2, memory: 1);
      final result = scores.add(ThinkingFillerCategory.generic, 7);
      expect(identical(result, scores), isTrue);
      expect(result.analytical, 2);
      expect(result.memory, 1);
      // A negative generic delta is likewise a no-op identity.
      expect(
        identical(scores.add(ThinkingFillerCategory.generic, -3), scores),
        isTrue,
      );
    });

    test('add for each specific category only bumps that field', () {
      const base = CategoryScores();
      expect(
        base.add(ThinkingFillerCategory.analytical, 2).analytical,
        2,
      );
      expect(base.add(ThinkingFillerCategory.memory, -1).memory, -1);
      expect(base.add(ThinkingFillerCategory.emotional, 4).emotional, 4);
      expect(base.add(ThinkingFillerCategory.uncertain, 1).uncertain, 1);
      final bumped = base.add(ThinkingFillerCategory.memory, 3);
      expect(bumped.analytical, 0);
      expect(bumped.emotional, 0);
      expect(bumped.uncertain, 0);
    });

    test('equality and hashCode: equal values match, differing fields differ', () {
      const a = CategoryScores(analytical: 1, memory: 2, emotional: 3, uncertain: 4);
      const b = CategoryScores(analytical: 1, memory: 2, emotional: 3, uncertain: 4);
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(
        a ==
            const CategoryScores(
              analytical: 9,
              memory: 2,
              emotional: 3,
              uncertain: 4,
            ),
        isFalse,
      );
      expect(
        a ==
            const CategoryScores(
              analytical: 1,
              memory: 2,
              emotional: 3,
              uncertain: 99,
            ),
        isFalse,
      );
      expect(a == Object(), isFalse);
    });
  });

  group('ClassificationResult equality and _sameStrings (354-362)', () {
    test('equal results with equal tokens are equal and hash equal', () {
      const a = ClassificationResult(
        category: ThinkingFillerCategory.memory,
        confidence: 0.5,
        scores: CategoryScores(memory: 2),
        matchedTokens: <String>['recall', 'memory'],
      );
      const b = ClassificationResult(
        category: ThinkingFillerCategory.memory,
        confidence: 0.5,
        scores: CategoryScores(memory: 2),
        matchedTokens: <String>['recall', 'memory'],
      );
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(const ClassificationResult(), const ClassificationResult());
      expect(
        const ClassificationResult().hashCode,
        const ClassificationResult().hashCode,
      );
    });

    test('_sameStrings length mismatch makes results unequal', () {
      const a = ClassificationResult(matchedTokens: <String>['recall']);
      const longer = ClassificationResult(
        matchedTokens: <String>['recall', 'memory'],
      );
      const empty = ClassificationResult();
      expect(a == longer, isFalse);
      expect(empty == a, isFalse);
      expect(longer == a, isFalse);
    });

    test('_sameStrings element mismatch (same length) makes results unequal', () {
      const a = ClassificationResult(
        matchedTokens: <String>['recall', 'memory'],
      );
      const differentSecond = ClassificationResult(
        matchedTokens: <String>['recall', 'history'],
      );
      const differentFirst = ClassificationResult(
        matchedTokens: <String>['remember', 'memory'],
      );
      expect(a == differentSecond, isFalse);
      expect(a == differentFirst, isFalse);
    });

    test('inequality by category, confidence, scores and foreign type', () {
      const base = ClassificationResult(
        category: ThinkingFillerCategory.memory,
        confidence: 1.0,
        scores: CategoryScores(memory: 1),
        matchedTokens: <String>['recall'],
      );
      expect(
        base ==
            const ClassificationResult(
              category: ThinkingFillerCategory.analytical,
              confidence: 1.0,
              scores: CategoryScores(memory: 1),
              matchedTokens: <String>['recall'],
            ),
        isFalse,
      );
      expect(
        base ==
            const ClassificationResult(
              category: ThinkingFillerCategory.memory,
              confidence: 0.25,
              scores: CategoryScores(memory: 1),
              matchedTokens: <String>['recall'],
            ),
        isFalse,
      );
      expect(
        base ==
            const ClassificationResult(
              category: ThinkingFillerCategory.memory,
              confidence: 1.0,
              scores: CategoryScores(memory: 2),
              matchedTokens: <String>['recall'],
            ),
        isFalse,
      );
      expect(base == Object(), isFalse);
    });
  });

  group('CancelOutcome and FillerSelection value semantics (693-697,719-730)', () {
    test('CancelOutcome equality, hashCode and exact toString', () {
      const a = CancelOutcome(CancelReason.answerArrived, 1);
      const b = CancelOutcome(CancelReason.answerArrived, 1);
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(a.toString(), 'CancelOutcome(CancelReason.answerArrived, 1)');
      expect(
        const CancelOutcome(CancelReason.invalidated, 3).toString(),
        'CancelOutcome(CancelReason.invalidated, 3)',
      );
      expect(a == const CancelOutcome(CancelReason.inferenceError, 1), isFalse);
      expect(a == const CancelOutcome(CancelReason.answerArrived, 2), isFalse);
      expect(a == Object(), isFalse);
    });

    test('FillerSelection equality and hashCode across every field', () {
      const a = FillerSelection(
        attempt: 1,
        category: ThinkingFillerCategory.memory,
        fillerIndex: 2,
        maxPrepareMs: 3200,
        maxAsideMs: 3200,
      );
      const b = FillerSelection(
        attempt: 1,
        category: ThinkingFillerCategory.memory,
        fillerIndex: 2,
        maxPrepareMs: 3200,
        maxAsideMs: 3200,
      );
      expect(a, b);
      expect(a.hashCode, b.hashCode);
      expect(
        a ==
            const FillerSelection(
              attempt: 2,
              category: ThinkingFillerCategory.memory,
              fillerIndex: 2,
              maxPrepareMs: 3200,
              maxAsideMs: 3200,
            ),
        isFalse,
      );
      expect(
        a ==
            const FillerSelection(
              attempt: 1,
              category: ThinkingFillerCategory.analytical,
              fillerIndex: 2,
              maxPrepareMs: 3200,
              maxAsideMs: 3200,
            ),
        isFalse,
      );
      expect(
        a ==
            const FillerSelection(
              attempt: 1,
              category: ThinkingFillerCategory.memory,
              fillerIndex: null,
              maxPrepareMs: 3200,
              maxAsideMs: 3200,
            ),
        isFalse,
      );
      expect(
        a ==
            const FillerSelection(
              attempt: 1,
              category: ThinkingFillerCategory.memory,
              fillerIndex: 2,
              maxPrepareMs: 100,
              maxAsideMs: 3200,
            ),
        isFalse,
      );
      expect(
        a ==
            const FillerSelection(
              attempt: 1,
              category: ThinkingFillerCategory.memory,
              fillerIndex: 2,
              maxPrepareMs: 3200,
              maxAsideMs: 100,
            ),
        isFalse,
      );
      expect(a == Object(), isFalse);
    });
  });

  group('msOr / finiteOr / saturatingAddU64 saturation edges (68,74)', () {
    test('non-finite inputs fall back; huge finite saturates to maxU64 pattern', () {
      expect(msOr(double.infinity, 42), 42);
      expect(msOr(double.negativeInfinity, 42), 42);
      expect(msOr(double.nan, 42), 42);
      expect(msOr(null, 42), 42);
      expect(msOr(1e30, 0), -1);
      expect(msOr(double.infinity, 0), 0);
      expect(finiteOr(double.nan, 7), 7);
      expect(finiteOr(2.5, 7), 2.5);
    });

    test('saturatingAddU64 wraps to u64::MAX pattern instead of overflowing', () {
      expect(saturatingAddU64(10, 5), 15);
      expect(saturatingAddU64(-1, 1), -1);
      expect(saturatingAddU64(-2, 10), -1);
      expect(saturatingAddU64(0, 0), 0);
    });
  });

  group('TurnPacing disabled policy (737-738, 816)', () {
    test('disabled policy: idle phase, no deadline, all arming refused', () {
      final turn = TurnPacing(
        policy(enabled: false),
        window(<double>[1200]),
        5000,
      );
      expect(turn.phase, PacingPhase.idle);
      expect(turn.deadline.isDisabled, isTrue);
      expect(turn.deadline, const InitialDeadline.disabled());
      expect(turn.nextEligibleAtMs, isNull);
      expect(turn.isClosed, isFalse);
      expect(turn.attempts, 0);
      expect(turn.committed, 0);
      expect(turn.spoken, 0);
      // Line 816: delay == null -> false at any clock value.
      expect(turn.initialOpportunityDue(0), isFalse);
      expect(turn.initialOpportunityDue(5000), isFalse);
      expect(turn.initialOpportunityDue(999999999), isFalse);
      expect(turn.armOpportunity(999999999, Opportunity.initial), isNull);
      expect(turn.armOpportunity(999999999, Opportunity.interval), isNull);
      expect(turn.committed, 0);
      expect(turn.phase, PacingPhase.idle);
      // skipInitial is a no-op for a disabled policy.
      turn.skipInitial(6000);
      expect(turn.phase, PacingPhase.idle);
      expect(turn.nextEligibleAtMs, isNull);
      expect(turn.lastTransitionMs, 5000);
      expect(turn.fire(6000), isFalse);
      expect(turn.disarm(6000), DisarmOutcome.ignored);
    });

    test('disabled policy still observes reasoning and settles via onAnswer/cancel', () {
      final turn = TurnPacing(
        policy(enabled: false),
        window(<double>[1200]),
        100,
      );
      final seen = turn.observeReasoning('please recall the earlier memory ');
      expect(seen.category, ThinkingFillerCategory.memory);
      expect(turn.onAnswer(200), isNull);
      expect(turn.isClosed, isTrue);
      expect(turn.lastTransitionMs, 200);
      expect(turn.phase, PacingPhase.idle);

      final cancelled = TurnPacing(
        policy(enabled: false),
        window(<double>[1200]),
        100,
      );
      expect(cancelled.cancel(CancelReason.invalidated, 300), isNull);
      expect(cancelled.phase, PacingPhase.settled);
      expect(cancelled.lastTransitionMs, 300);
    });

    test('enabled but ultra-fast (disabled deadline): staging, interval scheduled, initial never due', () {
      final turn = TurnPacing(policy(), window(<double>[200]), 1000);
      expect(turn.deadline.isDisabled, isTrue);
      expect(turn.phase, PacingPhase.staging);
      expect(turn.nextEligibleAtMs, 1000 + 15000);
      expect(turn.initialOpportunityDue(999999), isFalse);
      // Interval arm before eligibility is refused; at eligibility it arms
      // even though the initial opportunity was never done/disabled-deadline.
      expect(turn.armOpportunity(1000, Opportunity.interval), isNull);
      final sel = turn.armOpportunity(16000, Opportunity.interval);
      expect(sel, isNotNull);
      expect(sel!.attempt, 1);
      expect(turn.armedAttempt, 1);
    });
  });

  group('armedAttempt and lastTransitionMs lifecycle (772, 781)', () {
    test('track arm -> fire -> disarm (rearmed) -> arm -> fire -> disarm (closed)', () {
      final turn = TurnPacing(policy(maxFillers: 2), window(<double>[1200]), 1000);
      expect(turn.armedAttempt, isNull);
      expect(turn.lastTransitionMs, 1000);

      final due = dueMs(turn);
      final first = turn.armOpportunity(due, Opportunity.initial)!;
      expect(turn.armedAttempt, first.attempt);
      expect(turn.armedAttempt, 1);
      expect(turn.lastTransitionMs, due);

      expect(turn.fire(due + 10), isTrue);
      expect(turn.armedAttempt, 1);
      expect(turn.lastTransitionMs, due + 10);

      expect(turn.disarm(due + 900), DisarmOutcome.rearmed);
      expect(turn.armedAttempt, isNull);
      expect(turn.lastTransitionMs, due + 900);

      final next = turn.nextEligibleAtMs!;
      final second = turn.armOpportunity(next, Opportunity.interval)!;
      expect(second.attempt, 2);
      expect(turn.armedAttempt, 2);
      expect(turn.lastTransitionMs, next);

      expect(turn.fire(next + 5), isTrue);
      expect(turn.armedAttempt, 2);
      expect(turn.lastTransitionMs, next + 5);
      expect(turn.disarm(next + 100), DisarmOutcome.closed);
      expect(turn.armedAttempt, isNull);
      expect(turn.lastTransitionMs, next + 100);
    });

    test('onAnswer and cancel clear armedAttempt and stamp lastTransitionMs', () {
      final samples = window(<double>[1200]);
      final due = dueMs(TurnPacing(policy(), samples, 1000));

      final answered = TurnPacing(policy(), samples, 1000);
      answered.armOpportunity(due, Opportunity.initial);
      expect(answered.armedAttempt, 1);
      expect(
        answered.onAnswer(due + 7),
        const CancelOutcome(CancelReason.answerArrived, 1),
      );
      expect(answered.armedAttempt, isNull);
      expect(answered.lastTransitionMs, due + 7);

      final cancelled = TurnPacing(policy(), samples, 1000);
      cancelled.armOpportunity(due, Opportunity.initial);
      expect(cancelled.cancel(CancelReason.assistantEnd, due + 9),
          const CancelOutcome(CancelReason.assistantEnd, 1));
      expect(cancelled.armedAttempt, isNull);
      expect(cancelled.lastTransitionMs, due + 9);

      final settled = TurnPacing(policy(), samples, 1000);
      settled.settle(due + 11);
      expect(settled.phase, PacingPhase.settled);
      expect(settled.lastTransitionMs, due + 11);
      expect(settled.armedAttempt, isNull);
    });

    test('skipInitial stamps lastTransitionMs and schedules interval', () {
      final turn = TurnPacing(policy(), window(<double>[1200]), 1000);
      turn.skipInitial(2000);
      expect(turn.lastTransitionMs, 2000);
      expect(turn.nextEligibleAtMs, 2000 + 15000);
      expect(turn.armedAttempt, isNull);
    });
  });

  group('resetEvidence (825) and interval guard (852)', () {
    test('resetEvidence clears buffered evidence between opportunities', () {
      final turn = TurnPacing(policy(), window(<double>[1200]), 1000);
      final before = turn.observeReasoning('I recall the earlier memory ');
      expect(before.category, ThinkingFillerCategory.memory);
      expect(before.scores.memory, greaterThan(0));

      turn.resetEvidence();
      final after = turn.observeReasoning('');
      expect(after.category, ThinkingFillerCategory.generic);
      expect(after.confidence, 0.0);
      expect(after.scores, const CategoryScores());
      expect(after.matchedTokens, isEmpty);

      // Fresh evidence after a reset classifies from scratch.
      final fresh = turn.observeReasoning('maybe perhaps I am unsure ');
      expect(fresh.category, ThinkingFillerCategory.uncertain);
    });

    test('interval opportunity refused before initial arm done (line 852)', () {
      final turn = TurnPacing(policy(), window(<double>[1200]), 1000);
      final due = dueMs(turn);
      // Even well past the initial deadline, interval kind is refused
      // while the initial opportunity is pending and deadline is armed.
      expect(turn.armOpportunity(due + 100000, Opportunity.interval), isNull);
      expect(turn.committed, 0);
      expect(turn.attempts, 0);
      expect(turn.phase, PacingPhase.staging);
      expect(turn.armedAttempt, isNull);
      // The initial kind then arms normally at the same clock.
      final sel = turn.armOpportunity(due + 100000, Opportunity.initial);
      expect(sel, isNotNull);
      expect(sel!.attempt, 1);
    });
  });

  group('non-generic filler fallback to generic (862-864)', () {
    test('analytical evidence but only generic filler enabled -> generic index 0', () {
      final turn = TurnPacing(
        policy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(
              text: 'generic only',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
          ],
        ),
        window(<double>[1200]),
        1000,
      );
      turn.observeReasoning('let me analyze and compute the formula ');
      final due = dueMs(turn);
      final sel = turn.armOpportunity(due, Opportunity.initial)!;
      expect(sel.category, ThinkingFillerCategory.generic);
      expect(sel.fillerIndex, 0);
      expect(turn.usedCategories, <ThinkingFillerCategory>[
        ThinkingFillerCategory.generic,
      ]);
    });

    test('analytical filler present but disabled -> falls back to enabled generic', () {
      final turn = TurnPacing(
        policy(
          fillers: const <ThinkingFiller>[
            ThinkingFiller(
              text: 'analytical off',
              category: ThinkingFillerCategory.analytical,
              enabled: false,
            ),
            ThinkingFiller(
              text: 'generic on',
              category: ThinkingFillerCategory.generic,
              enabled: true,
            ),
          ],
        ),
        window(<double>[1200]),
        1000,
      );
      turn.observeReasoning('analyze compute derive proof ');
      final sel = turn.armOpportunity(dueMs(turn), Opportunity.initial)!;
      expect(sel.category, ThinkingFillerCategory.generic);
      expect(sel.fillerIndex, 1);
    });

    test('analytical evidence with no fillers at all -> generic category, null index, budgeted', () {
      final turn = TurnPacing(
        policy(fillers: const <ThinkingFiller>[]),
        window(<double>[1200]),
        1000,
      );
      turn.observeReasoning('analyze compute derive proof ');
      final sel = turn.armOpportunity(dueMs(turn), Opportunity.initial)!;
      expect(sel.category, ThinkingFillerCategory.generic);
      expect(sel.fillerIndex, isNull);
      expect(sel.maxPrepareMs, defaultFillerSynthesisBudgetMs.toInt());
      expect(turn.usedCategories, <ThinkingFillerCategory>[
        ThinkingFillerCategory.generic,
      ]);
    });
  });

  group('commit cap observable closure (841/847 defensive guards)', () {
    test('reaching maxFillers closes pacing; further arming refused', () {
      final turn = TurnPacing(policy(maxFillers: 1), window(<double>[1200]), 1000);
      final due = dueMs(turn);
      expect(turn.armOpportunity(due, Opportunity.initial), isNotNull);
      expect(turn.committed, 1);
      expect(turn.maxFillers, 1);
      expect(turn.maxAttempts, 2);
      // Arming closes pacing as soon as the commit cap is reached.
      expect(turn.isClosed, isTrue);
      expect(turn.fire(due + 1), isTrue);
      expect(turn.disarm(due + 100), DisarmOutcome.closed);
      expect(turn.armOpportunity(due + 99999, Opportunity.interval), isNull);
      expect(turn.armOpportunity(due + 99999, Opportunity.initial), isNull);
      expect(turn.committed, 1);
      expect(turn.attempts, 1);
    });
  });
}
