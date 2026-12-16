// SPDX-License-Identifier: MIT

import 'dart:math';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/reconnect_policy.dart';

/// Deterministic [Random] yielding scripted doubles in order (cycling).
class _ScriptedRandom implements Random {
  _ScriptedRandom(this.values);
  final List<double> values;
  var _index = 0;

  @override
  double nextDouble() => values[_index++ % values.length];

  @override
  int nextInt(int max) => 0;

  @override
  bool nextBool() => false;
}

void main() {
  group('defaults', () {
    test('documented defaults are exposed', () {
      const policy = ReconnectPolicy();
      expect(policy.initialDelay, const Duration(seconds: 1));
      expect(policy.multiplier, 2);
      expect(policy.maxDelay, const Duration(seconds: 30));
      expect(policy.maxAttempts, 5);
      expect(policy.jitterRatio, 0.2);
    });

    test('default deterministic schedule doubles 1,2,4,8,16 then caps', () {
      const policy = ReconnectPolicy(jitterRatio: 0);
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 2));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(4), const Duration(seconds: 8));
      expect(policy.delayForAttempt(5), const Duration(seconds: 16));
      expect(policy.delayForAttempt(6), const Duration(seconds: 30));
    });
  });

  group('attempt numbering boundaries', () {
    const policy = ReconnectPolicy(jitterRatio: 0);

    test('attempt 0 and negative attempts fall back to initialDelay', () {
      expect(policy.delayForAttempt(0), const Duration(seconds: 1));
      expect(policy.delayForAttempt(-1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(-100), const Duration(seconds: 1));
    });

    test('shouldAttempt rejects 0, negatives, and maxAttempts+1', () {
      expect(policy.shouldAttempt(-1), isFalse);
      expect(policy.shouldAttempt(0), isFalse);
      expect(policy.shouldAttempt(1), isTrue);
      expect(policy.shouldAttempt(5), isTrue);
      expect(policy.shouldAttempt(6), isFalse);
      expect(policy.shouldAttempt(1000), isFalse);
    });

    test('maxAttempts 0 disables every attempt', () {
      const policy = ReconnectPolicy(maxAttempts: 0);
      expect(policy.shouldAttempt(0), isFalse);
      expect(policy.shouldAttempt(1), isFalse);
    });

    test('maxAttempts 1 allows only the first attempt', () {
      const policy = ReconnectPolicy(maxAttempts: 1);
      expect(policy.shouldAttempt(1), isTrue);
      expect(policy.shouldAttempt(2), isFalse);
    });
  });

  group('multiplier boundaries', () {
    test('multiplier 1 gives a flat schedule at initialDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 3),
        multiplier: 1,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 3));
      expect(policy.delayForAttempt(2), const Duration(seconds: 3));
      expect(policy.delayForAttempt(100), const Duration(seconds: 3));
    });

    test('multiplier 1 with initialDelay above maxDelay caps attempts > 1', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 60),
        multiplier: 1,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(2), const Duration(seconds: 30));
      expect(policy.delayForAttempt(50), const Duration(seconds: 30));
    });

    test('fractional multiplier 1.5 grows by 1.5x per attempt', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 2),
        multiplier: 1.5,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(2), const Duration(seconds: 3));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4, milliseconds: 500));
      expect(
        policy.delayForAttempt(4),
        const Duration(seconds: 6, milliseconds: 750),
      );
    });

    test('microsecond-exact factor rounds to nearest microsecond', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(microseconds: 3),
        multiplier: 1.5,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      // 3 * 1.5 = 4.5 -> rounds to 5 (Dart round: half away from zero).
      expect(policy.delayForAttempt(2), const Duration(microseconds: 5));
    });

    test('exact-cap boundary: base equal to maxDelay returns maxDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 4),
        multiplier: 2,
        maxDelay: Duration(seconds: 8),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(2), const Duration(seconds: 8));
      // One microsecond under the cap stays under.
      const under = ReconnectPolicy(
        initialDelay: Duration(microseconds: 7999999),
        multiplier: 1,
        maxDelay: Duration(seconds: 8),
        jitterRatio: 0,
      );
      expect(
        under.delayForAttempt(2),
        const Duration(microseconds: 7999999),
      );
    });

    test('zero initialDelay stays zero at every attempt', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration.zero,
        multiplier: 3,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), Duration.zero);
      expect(policy.delayForAttempt(10), Duration.zero);
    });

    test('zero maxDelay caps all attempts including 0 and 1 to zero', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 5),
        multiplier: 2,
        maxDelay: Duration.zero,
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(0), Duration.zero);
      expect(policy.delayForAttempt(1), Duration.zero);
      expect(policy.delayForAttempt(2), Duration.zero);
      expect(policy.delayForAttempt(9), Duration.zero);
    });
  });

  group('doc-stated cap invariant', () {
    test('attempts <= 1 are also capped at maxDelay when initialDelay > maxDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 60),
        multiplier: 2,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(-1), const Duration(seconds: 30));
      expect(policy.delayForAttempt(0), const Duration(seconds: 30));
      expect(policy.delayForAttempt(1), const Duration(seconds: 30));
      expect(policy.delayForAttempt(2), const Duration(seconds: 30));
      expect(policy.delayForAttempt(0), lessThanOrEqualTo(policy.maxDelay));
      expect(policy.delayForAttempt(1), lessThanOrEqualTo(policy.maxDelay));
    });
  });

  group('jitter extremes via scripted Random', () {
    test('nextDouble 0 with jitterRatio 1 floors the delay to zero', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 10),
        maxDelay: const Duration(seconds: 60),
        jitterRatio: 1,
        random: _ScriptedRandom([0.0]),
      );
      // (0 * 2 - 1) * 1 = -1 -> 10s * 0 = 0.
      expect(policy.delayForAttempt(1), Duration.zero);
      expect(policy.delayForAttempt(3), Duration.zero);
    });

    test('nextDouble 0.5 is the neutral point: delay equals base', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 10),
        maxDelay: const Duration(seconds: 60),
        jitterRatio: 0.2,
        random: _ScriptedRandom([0.5]),
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 10));
    });

    test('nextDouble near 1 with jitterRatio 1 doubles base, clamped to max', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 10),
        multiplier: 2,
        maxDelay: const Duration(seconds: 15),
        jitterRatio: 1,
        random: _ScriptedRandom([0.999999]),
      );
      // Attempt 1: ~10s * 1.999996 = ~20s -> clamped to 15s max.
      expect(policy.delayForAttempt(1), const Duration(seconds: 15));
    });

    test('scripted sequence applies per-call jitter in order and cycles', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 10),
        maxDelay: const Duration(seconds: 60),
        jitterRatio: 0.2,
        random: _ScriptedRandom([0.0, 1.0, 0.5]),
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 8));
      expect(policy.delayForAttempt(1), const Duration(seconds: 12));
      expect(policy.delayForAttempt(1), const Duration(seconds: 10));
      // Cycles back to the first scripted value.
      expect(policy.delayForAttempt(1), const Duration(seconds: 8));
    });

    test('jitterRatio 1 without a seed stays within [0, maxDelay]', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 5),
        multiplier: 2,
        maxDelay: Duration(seconds: 20),
        jitterRatio: 1,
      );
      for (var attempt = 1; attempt <= 8; attempt++) {
        for (var i = 0; i < 20; i++) {
          final d = policy.delayForAttempt(attempt);
          expect(d, greaterThanOrEqualTo(Duration.zero));
          expect(d, lessThanOrEqualTo(policy.maxDelay));
        }
      }
    });

    test('seeded Random is reproducible across policy instances', () {
      ReconnectPolicy seeded() => ReconnectPolicy(
        initialDelay: const Duration(seconds: 1),
        multiplier: 2,
        maxDelay: const Duration(seconds: 30),
        random: Random(42),
      );
      final a = seeded();
      final b = seeded();
      for (var attempt = 1; attempt <= 6; attempt++) {
        expect(a.delayForAttempt(attempt), b.delayForAttempt(attempt));
      }
    });
  });

  group('step 2: exact values', () {
    test('custom constructor parameters are reflected exactly', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(milliseconds: 250),
        multiplier: 3.5,
        maxDelay: Duration(minutes: 2),
        maxAttempts: 9,
        jitterRatio: 0.5,
      );
      expect(policy.initialDelay, const Duration(milliseconds: 250));
      expect(policy.multiplier, 3.5);
      expect(policy.maxDelay, const Duration(minutes: 2));
      expect(policy.maxAttempts, 9);
      expect(policy.jitterRatio, 0.5);
    });

    test('exact exponential schedule for a custom policy, incl cap', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(milliseconds: 500),
        multiplier: 3,
        maxDelay: Duration(seconds: 10),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(milliseconds: 500));
      expect(policy.delayForAttempt(2), const Duration(milliseconds: 1500));
      expect(policy.delayForAttempt(3), const Duration(milliseconds: 4500));
      // 500ms * 27 = 13.5s > 10s cap.
      expect(policy.delayForAttempt(4), const Duration(seconds: 10));
      expect(policy.delayForAttempt(5), const Duration(seconds: 10));
    });

    test('attempt 0 and negative fall back to the custom initialDelay exactly', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(milliseconds: 750),
        multiplier: 4,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(0), const Duration(milliseconds: 750));
      expect(policy.delayForAttempt(-7), const Duration(milliseconds: 750));
    });

    test('shouldAttempt boundaries at a custom maxAttempts', () {
      const policy = ReconnectPolicy(maxAttempts: 3);
      expect(policy.shouldAttempt(0), isFalse);
      expect(policy.shouldAttempt(1), isTrue);
      expect(policy.shouldAttempt(3), isTrue);
      expect(policy.shouldAttempt(4), isFalse);
    });

    test('large exponents saturate exactly at maxDelay via public delays', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 2,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1000), const Duration(seconds: 30));
      expect(policy.delayForAttempt(10000), const Duration(seconds: 30));
    });

    test('large exponent with multiplier 1 stays exactly at initialDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 2),
        multiplier: 1,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(100000), const Duration(seconds: 2));
    });
  });

  group('constructor assertions', () {
    test('multiplier below 1 asserts', () {
      expect(() => ReconnectPolicy(multiplier: 0.5), throwsA(isA<AssertionError>()));
      expect(() => ReconnectPolicy(multiplier: 0), throwsA(isA<AssertionError>()));
    });

    test('multiplier exactly 1 and large multipliers are accepted', () {
      expect(const ReconnectPolicy(multiplier: 1).multiplier, 1);
      expect(const ReconnectPolicy(multiplier: 100).multiplier, 100);
    });

    test('jitterRatio outside [0, 1] asserts; endpoints accepted', () {
      expect(() => ReconnectPolicy(jitterRatio: -0.1), throwsA(isA<AssertionError>()));
      expect(() => ReconnectPolicy(jitterRatio: 1.1), throwsA(isA<AssertionError>()));
      expect(const ReconnectPolicy(jitterRatio: 0).jitterRatio, 0);
      expect(const ReconnectPolicy(jitterRatio: 1).jitterRatio, 1);
    });
  });
}
