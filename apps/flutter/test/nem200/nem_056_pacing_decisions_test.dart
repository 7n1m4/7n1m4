// SPDX-License-Identifier: MIT
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/speech/pacing_decisions.dart';

void main() {
  group('TtftWindow bounded ring and deadline calibration', () {
    test('rejects non-finite/negative samples, drops oldest, clamps percentile q', () {
      final w = TtftWindow.withCapacity(3);
      expect(w.push(100.0), isTrue);
      expect(w.push(-1.0), isFalse);
      expect(w.push(double.nan), isFalse);
      expect(w.push(double.infinity), isFalse);
      expect(w.push(200.0), isTrue);
      expect(w.push(300.0), isTrue);
      expect(w.len, 3);
      expect(w.isEmpty, isFalse);
      expect(w.samples, [100.0, 200.0, 300.0]);

      expect(w.push(400.0), isTrue);
      expect(w.len, 3);
      expect(w.samples, [200.0, 300.0, 400.0]);

      w.clear();
      expect(w.isEmpty, isTrue);
      expect(w.percentile(0.9), isNull);

      w
        ..push(10.0)
        ..push(20.0)
        ..push(30.0);
      expect(w.percentile(0.0), 10.0);
      expect(w.percentile(1.0), 30.0);
      expect(w.percentile(double.nan), 10.0); // NaN q clamps to 0.0
      expect(w.percentile(-5.0), 10.0);
      expect(w.percentile(9.0), 30.0);
    });
  });

  test('calculateInitialDeadline: disabled, empty, ultra-fast, calibrated, clamped', () {
    const disabled = PacingPolicy(enabled: false);
    expect(
      calculateInitialDeadline(disabled, TtftWindow()),
      const InitialDeadline.disabled(),
    );

    const empty = PacingPolicy(enabled: true);
    expect(
      calculateInitialDeadline(empty, TtftWindow()),
      const InitialDeadline.afterMs(1800),
    );

    // p90 at/below 700 ms is ultra-fast: initial opportunity skipped.
    final fast = TtftWindow()..push(500.0)..push(600.0)..push(700.0);
    expect(
      calculateInitialDeadline(empty, fast),
      const InitialDeadline.disabled(),
    );

    // Single 1000 ms sample: mu=1000, deviation=0, deadline=1000, in bounds.
    final one = TtftWindow()..push(1000.0);
    expect(
      calculateInitialDeadline(empty, one),
      const InitialDeadline.afterMs(1000),
    );

    // Clamped up to armMinMs and down to armMaxMs.
    const clamped = PacingPolicy(
      enabled: true,
      armMinMs: 2000.0,
      armMaxMs: 500.0,
    );
    expect(
      calculateInitialDeadline(clamped, one),
      const InitialDeadline.afterMs(2000),
    );
  });

  test('CategoryClassifier classifies categories, honors negation, is chunk-invariant', () {
    const policy = PacingPolicy(enabled: true, categoryThreshold: 1.0);

    // Partial trailing word is not evaluated as a token.
    final partial = CategoryClassifier(policy);
    expect(
      partial.consume('calculat').category,
      ThinkingFillerCategory.generic,
    );

    final result = CategoryClassifier(policy).consume('compute code ');
    expect(result.category, ThinkingFillerCategory.analytical);
    expect(result.scores.analytical, 2);
    expect(result.matchedTokens, <String>['compute', 'code']);

    // Negation within 3 tokens flips the sign; net never reaches threshold.
    final negated = CategoryClassifier(policy);
    final negatedResult = negated.consume('not calculate ');
    expect(negatedResult.category, ThinkingFillerCategory.generic);
    expect(negatedResult.scores.analytical, -1);
    expect(negatedResult.matchedTokens, <String>['calculate']);

    // Chunk-invariant: same result as consuming the whole string at once.
    final chunked = CategoryClassifier(policy);
    for (final c in <String>['calcu', 'late ', 'compute']) {
      chunked.consume(c);
    }
    final chunkedResult = chunked.consume('');
    final wholeClassifier = CategoryClassifier(policy)
      ..consume('calculate compute');
    final wholeResult = wholeClassifier.consume('');
    expect(chunkedResult.category, wholeResult.category);
    expect(chunkedResult.matchedTokens, wholeResult.matchedTokens);

    // Bounded evidence buffer never exceeds maxChars.
    final bounded = CategoryClassifier.withLimits(1.0, 6);
    bounded.consume('remembering yesterday before');
    expect(bounded.bufferedChars(), 6);
  });

  test('TurnPacing disabled/default policy: idle phase, disabled deadline, no arm', () {
    final off = TurnPacing(
      const PacingPolicy(enabled: false),
      TtftWindow(),
      10000,
    );
    expect(off.phase, PacingPhase.idle);
    expect(off.deadline.isDisabled, isTrue);
    expect(off.deadline.afterMs, isNull);
    expect(off.armOpportunity(10000, Opportunity.initial), isNull);
    expect(off.attempts, 0);
    expect(off.committed, 0);
    expect(off.isClosed, isFalse);

    // Enabled with no TTFT samples: staging, default 1800 ms deadline, not yet due.
    final on = TurnPacing(const PacingPolicy(enabled: true), TtftWindow(), 10000);
    expect(on.phase, PacingPhase.staging);
    expect(on.deadline.afterMs, 1800);
    expect(on.initialOpportunityDue(10000), isFalse);
    expect(on.initialOpportunityDue(11799), isFalse);
    expect(on.initialOpportunityDue(11800), isTrue);
  });

  test('TurnPacing state machine: arm -> fire -> disarm -> rearm -> close', () {
    const policy = PacingPolicy(enabled: true);
    final samples = TtftWindow();
    final pacing = TurnPacing(policy, samples, 10000);

    final first = pacing.armOpportunity(11800, Opportunity.initial);
    expect(first, isNotNull);
    expect(first!.attempt, 1);
    expect(first.category, ThinkingFillerCategory.generic);
    expect(first.fillerIndex, isNull);
    expect(first.maxPrepareMs, 3200);
    expect(first.maxAsideMs, 3200);
    expect(pacing.phase, PacingPhase.fillerArmed);
    expect(pacing.attempts, 1);
    expect(pacing.committed, 1);
    expect(pacing.armedAttempt, 1);

    expect(pacing.fire(11800), isTrue);
    expect(pacing.phase, PacingPhase.fillerActive);
    expect(pacing.spoken, 1);

    expect(pacing.disarm(11800), DisarmOutcome.rearmed);
    expect(pacing.phase, PacingPhase.staging);
    expect(pacing.nextEligibleAtMs, 11800 + 15000);

    final second = pacing.armOpportunity(26800, Opportunity.interval);
    expect(second, isNotNull);
    expect(second!.attempt, 2);
    expect(pacing.committed, 2);

    expect(pacing.fire(26800), isTrue);
    expect(pacing.disarm(26800), DisarmOutcome.rearmed);
    expect(pacing.nextEligibleAtMs, 26800 + 15000);

    final third = pacing.armOpportunity(41800, Opportunity.interval);
    expect(third, isNotNull);
    expect(pacing.committed, 3); // reaches commit cap

    expect(pacing.fire(41800), isTrue);
    expect(pacing.disarm(41800), DisarmOutcome.closed);
    expect(pacing.phase, PacingPhase.settled);
    expect(pacing.isClosed, isTrue);
    expect(pacing.armOpportunity(41800, Opportunity.interval), isNull);
  });

  test('Synthesis budgets and saturating u64 helpers', () {
    expect(msOr(null, defaultFillerSynthesisBudgetMs), 3200);
    expect(msOr(null, defaultSynthesisBudgetMs), 3200);
    expect(msOr(double.nan, 100.0), 100); // NaN falls back to default
    expect(msOr(-5.0, 100.0), 0); // negative clamps to 0

    // u64 saturating add used by deadline/interval math.
    expect(saturatingAddU64(100, 200), 300);
    expect(saturatingAddU64(maxU64, 1), maxU64);
  });
}
