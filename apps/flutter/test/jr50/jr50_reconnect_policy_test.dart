// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/reconnect_policy.dart';

void main() {
  group('ReconnectPolicy', () {
    test('first attempt delay starts at configured initial/base delay', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 3),
        maxDelay: Duration(seconds: 60),
        multiplier: 2,
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 3));
    });

    test('consecutive failures increase delay exponentially', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        maxDelay: Duration(seconds: 60),
        multiplier: 2,
        jitterRatio: 0,
      );
      expect(policy.delayForAttempt(1), const Duration(seconds: 1));
      expect(policy.delayForAttempt(2), const Duration(seconds: 2));
      expect(policy.delayForAttempt(3), const Duration(seconds: 4));
      expect(policy.delayForAttempt(4), const Duration(seconds: 8));
      expect(policy.delayForAttempt(5), const Duration(seconds: 16));
    });

    test('delay never exceeds max cap even after 50+ attempts, no overflow', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 1),
        maxDelay: Duration(seconds: 30),
        multiplier: 2,
        jitterRatio: 0,
      );
      for (var attempt = 6; attempt <= 60; attempt++) {
        final delay = policy.delayForAttempt(attempt);
        expect(delay.inSeconds, lessThanOrEqualTo(30));
      }
      expect(policy.delayForAttempt(50), const Duration(seconds: 30));
      expect(policy.delayForAttempt(60), const Duration(seconds: 30));
    });

    test('stateless schedule returns to initial delay for attempt 1 (reset semantics)', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 2),
        maxDelay: Duration(seconds: 30),
        multiplier: 2,
        jitterRatio: 0,
      );
      // Compute high attempts first; there is no accumulated attempt counter.
      policy.delayForAttempt(20);
      policy.delayForAttempt(50);
      // Attempt 1 is always the initial delay — no state to carry over.
      expect(policy.delayForAttempt(1), const Duration(seconds: 2));
      expect(policy.delayForAttempt(1), const Duration(seconds: 2));
    });

    test('delay is always non-negative even with jitter enabled', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 5),
        maxDelay: Duration(seconds: 30),
        multiplier: 2,
        jitterRatio: 1.0, // maximal jitter
      );
      for (var attempt = 1; attempt <= 20; attempt++) {
        final delay = policy.delayForAttempt(attempt);
        expect(delay, greaterThanOrEqualTo(Duration.zero));
        expect(delay.inSeconds, lessThanOrEqualTo(30));
      }
    });

    test('custom constructor parameters are respected', () {
      const policy = ReconnectPolicy(
        initialDelay: Duration(seconds: 7),
        maxDelay: Duration(seconds: 100),
        multiplier: 3,
        jitterRatio: 0,
      );
      expect(policy.initialDelay, const Duration(seconds: 7));
      expect(policy.maxDelay, const Duration(seconds: 100));
      expect(policy.multiplier, 3);
      expect(policy.delayForAttempt(1), const Duration(seconds: 7));
      expect(policy.delayForAttempt(2), const Duration(seconds: 21));
      expect(policy.delayForAttempt(3), const Duration(seconds: 63));
      expect(policy.delayForAttempt(4), const Duration(seconds: 100)); // capped
    });
  });
}
