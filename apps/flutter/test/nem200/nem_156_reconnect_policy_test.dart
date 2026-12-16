// SPDX-License-Identifier: MIT

library nem_156_reconnect_policy_test;

/// Deterministic edge-case coverage of `ReconnectPolicy`'s public API:
/// backoff bounds, attempt caps, statelessness, negative/zero attempts,
/// and jitter clamping. Every test is deterministic: jitter is exercised
/// either with `jitterRatio: 0` or with bounded assertions over repeated
/// calls, so no test depends on random output.

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/reconnect_policy.dart';

ReconnectPolicy _policy({
  Duration initialDelay = const Duration(seconds: 1),
  double multiplier = 2,
  Duration maxDelay = const Duration(seconds: 30),
  int maxAttempts = 5,
  double jitterRatio = 0.0,
}) =>
    ReconnectPolicy(
      initialDelay: initialDelay,
      multiplier: multiplier,
      maxDelay: maxDelay,
      maxAttempts: maxAttempts,
      jitterRatio: jitterRatio,
    );

void main() {
  group('ReconnectPolicy', () {
    test('delayForAttempt first attempt returns initialDelay', () {
      final policy = _policy(initialDelay: const Duration(seconds: 3));
      expect(policy.delayForAttempt(1), const Duration(seconds: 3));
    });

    test('delayForAttempt grows exponentially until capped at maxDelay', () {
      final policy = _policy(
        initialDelay: const Duration(seconds: 1),
        multiplier: 2,
        maxDelay: const Duration(seconds: 30),
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 2));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(4), const Duration(seconds: 8));
      expect(policy.delayForAttempt(5), const Duration(seconds: 16));
      expect(policy.delayForAttempt(6), const Duration(seconds: 30));
      expect(policy.delayForAttempt(100), const Duration(seconds: 30));
    });

    test('delayForAttempt attempts at or below 1 return initialDelay', () {
      final policy = _policy(initialDelay: const Duration(seconds: 5));
      expect(policy.delayForAttempt(1), const Duration(seconds: 5));
      expect(policy.delayForAttempt(0), const Duration(seconds: 5));
      expect(policy.delayForAttempt(-3), const Duration(seconds: 5));
      expect(policy.delayForAttempt(-1000), const Duration(seconds: 5));
    });

    test('delayForAttempt clamps initialDelay above maxDelay immediately', () {
      final policy = _policy(
        initialDelay: const Duration(seconds: 60),
        maxDelay: const Duration(seconds: 30),
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 30));
      expect(policy.delayForAttempt(2), const Duration(seconds: 30));
    });

    test('delayForAttempt is stateless: identical attempts repeat identically', () {
      final policy = _policy(multiplier: 3);
      final first = policy.delayForAttempt(4);
      for (var i = 0; i < 50; i++) {
        expect(policy.delayForAttempt(4), first);
      }
    });

    test('shouldAttempt is true within the inclusive budget', () {
      final policy = _policy(maxAttempts: 5);
      for (var attempt = 1; attempt <= 5; attempt++) {
        expect(policy.shouldAttempt(attempt), isTrue, reason: 'attempt $attempt');
      }
    });

    test('shouldAttempt rejects zero, negative, and beyond-max attempts', () {
      final policy = _policy(maxAttempts: 5);
      expect(policy.shouldAttempt(0), isFalse);
      expect(policy.shouldAttempt(-1), isFalse);
      expect(policy.shouldAttempt(-100), isFalse);
      expect(policy.shouldAttempt(6), isFalse);
      expect(policy.shouldAttempt(1000), isFalse);
    });

    test('shouldAttempt rejects every attempt when maxAttempts is zero', () {
      final policy = _policy(maxAttempts: 0);
      for (var attempt = -10; attempt <= 10; attempt++) {
        expect(policy.shouldAttempt(attempt), isFalse, reason: 'attempt $attempt');
      }
    });

    test('multiplier one keeps delay constant at initialDelay', () {
      final policy = _policy(
        initialDelay: const Duration(seconds: 7),
        multiplier: 1,
        maxDelay: const Duration(seconds: 30),
      );
      for (var attempt = 1; attempt <= 20; attempt++) {
        expect(policy.delayForAttempt(attempt), const Duration(seconds: 7));
      }
    });

    test('jitterRatio zero is deterministic across calls', () {
      final policy = _policy(jitterRatio: 0.0);
      final d1 = policy.delayForAttempt(3);
      final d2 = policy.delayForAttempt(3);
      expect(d1, d2);
      expect(d1, const Duration(seconds: 4));
    });

    test('jitter stays within [0, maxDelay] and within jitterRatio of base', () {
      final policy = _policy(
        initialDelay: const Duration(seconds: 1),
        maxDelay: const Duration(seconds: 30),
        jitterRatio: 0.2,
      );
      const lower = Duration(milliseconds: 800);
      const upper = Duration(milliseconds: 1200);
      for (var i = 0; i < 200; i++) {
        final delay = policy.delayForAttempt(1);
        expect(delay, greaterThanOrEqualTo(Duration.zero));
        expect(delay, lessThanOrEqualTo(const Duration(seconds: 30)));
        expect(
          delay,
          greaterThanOrEqualTo(lower),
          reason: 'delay $delay below jitter floor',
        );
        expect(
          delay,
          lessThanOrEqualTo(upper),
          reason: 'delay $delay above jitter ceiling',
        );
      }
    });

    test('jitter clamps to maxDelay instead of exceeding it', () {
      final policy = _policy(
        initialDelay: const Duration(seconds: 30),
        maxDelay: const Duration(seconds: 30),
        jitterRatio: 0.5,
      );
      for (var i = 0; i < 200; i++) {
        final delay = policy.delayForAttempt(1);
        expect(delay, greaterThanOrEqualTo(Duration.zero));
        expect(delay, lessThanOrEqualTo(const Duration(seconds: 30)));
      }
    });
  });
}
