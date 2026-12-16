// SPDX-License-Identifier: MIT

// Deterministic integration tests for [ReconnectPolicy]: exponential backoff
// schedule, jitter bounds, reset-on-connect (stateless attempt restart),
// max-delay cap, and max-attempts cancellation.

import 'dart:math';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/reconnect_policy.dart';

void main() {
  group('ReconnectPolicy backoff schedule', () {
    test('first attempt is the initial delay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 2,
        maxDelay: Duration(hours: 1),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
    });

    test('doubles each attempt with multiplier 2 until the cap', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 2,
        maxDelay: Duration(hours: 1),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 2));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(4), const Duration(seconds: 8));
      expect(policy.delayForAttempt(5), const Duration(seconds: 16));
      expect(policy.delayForAttempt(6), const Duration(seconds: 32));
    });

    test('delay is capped at maxDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 4,
        maxDelay: Duration(seconds: 30),
        jitterRatio: 0,
      );
      // 1, 4, 16, then 64 -> capped at 30.
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 4));
      expect(policy.delayForAttempt(3), const Duration(seconds: 16));
      expect(policy.delayForAttempt(4), const Duration(seconds: 30));
      expect(policy.delayForAttempt(10), const Duration(seconds: 30));
    });

    test('multiplier 1 produces a flat schedule', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 5),
        multiplier: 1,
        maxDelay: Duration(hours: 1),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 5));
      expect(policy.delayForAttempt(2), const Duration(seconds: 5));
      expect(policy.delayForAttempt(100), const Duration(seconds: 5));
    });

    test('initial delay larger than maxDelay is clamped', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(minutes: 5),
        maxDelay: Duration(seconds: 3),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 3));
    });
  });

  group('ReconnectPolicy cancellation budget', () {
    test('shouldAttempt allows attempts 1..maxAttempts only', () {
      const policy = ReconnectPolicy(maxAttempts: 5);
      for (var attempt = 1; attempt <= 5; attempt++) {
        expect(policy.shouldAttempt(attempt), isTrue,
            reason: 'attempt $attempt should be allowed');
      }
      expect(policy.shouldAttempt(0), isFalse);
      expect(policy.shouldAttempt(6), isFalse);
      expect(policy.shouldAttempt(-1), isFalse);
      expect(policy.shouldAttempt(100), isFalse);
    });

    test('default maxAttempts is 5', () {
      const policy = ReconnectPolicy();
      expect(policy.shouldAttempt(5), isTrue);
      expect(policy.shouldAttempt(6), isFalse);
    });
  });

  group('ReconnectPolicy jitter', () {
    test('jitterRatio 0 is deterministic and unjittered', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 2,
        maxDelay: Duration(hours: 1),
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
    });

    test('jittered delay stays within ±jitterRatio of base', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 10),
        multiplier: 2,
        maxDelay: const Duration(hours: 1),
        jitterRatio: 0.2,
        random: Random(42),
      );
      final baseMs = const Duration(seconds: 10).inMilliseconds;
      final lower = baseMs * 0.8;
      final upper = baseMs * 1.2;
      for (var i = 0; i < 50; i++) {
        final d = policy.delayForAttempt(1).inMilliseconds;
        expect(d, greaterThanOrEqualTo(lower));
        expect(d, lessThanOrEqualTo(upper));
      }
    });

    test('jitter is clamped at maxDelay and never negative', () {
      final policy = ReconnectPolicy(
        initialDelay: const Duration(seconds: 1),
        multiplier: 2,
        maxDelay: const Duration(seconds: 5),
        jitterRatio: 0.9,
        random: Random(7),
      );
      // Attempt 6 base = 32s -> capped at 5s; jittered stays in [0, 5s].
      for (var i = 0; i < 100; i++) {
        final d = policy.delayForAttempt(6);
        expect(d, greaterThanOrEqualTo(const Duration(seconds: 0)));
        expect(d, lessThanOrEqualTo(const Duration(seconds: 5)));
      }
    });
  });

  group('ReconnectPolicy reset-on-connect', () {
    test('policy is stateless: restarting at attempt 1 returns initialDelay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        multiplier: 2,
        maxDelay: Duration(hours: 1),
        jitterRatio: 0,
      );
      // Walk up the schedule, then restart.
      expect(policy.delayForAttempt(5), const Duration(seconds: 16));
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 2));
    });
  });
}
