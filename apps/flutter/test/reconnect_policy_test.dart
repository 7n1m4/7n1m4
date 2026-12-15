// SPDX-License-Identifier: MIT

import 'dart:math';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';

void main() {
  test('backoff doubles and caps', () {
    const policy = ReconnectPolicy(
      initialDelay: Duration(seconds: 1),
      multiplier: 2,
      maxDelay: Duration(seconds: 4),
      maxAttempts: 6,
      jitterRatio: 0,
    );
    expect(policy.delayForAttempt(1), const Duration(seconds: 1));
    expect(policy.delayForAttempt(2), const Duration(seconds: 2));
    expect(policy.delayForAttempt(3), const Duration(seconds: 4));
    expect(policy.delayForAttempt(4), const Duration(seconds: 4));
    expect(policy.delayForAttempt(5), const Duration(seconds: 4));
  });

  test('backoff saturates at maxDelay for a very large attempt', () {
    const policy = ReconnectPolicy(
      initialDelay: Duration(seconds: 1),
      multiplier: 2,
      maxDelay: Duration(seconds: 4),
      maxAttempts: 6,
      jitterRatio: 0,
    );
    expect(policy.delayForAttempt(1000), const Duration(seconds: 4));
    expect(policy.delayForAttempt(10000), const Duration(seconds: 4));
  });

  test('jittered delay stays within the ±20% band of the base schedule', () {
    final policy = ReconnectPolicy(
      initialDelay: const Duration(seconds: 1),
      multiplier: 2,
      maxDelay: const Duration(seconds: 30),
      random: Random(7),
    );
    const bases = <int>[1, 2, 4, 8, 16];
    for (var attempt = 1; attempt <= 5; attempt++) {
      final base = bases[attempt - 1] * Duration.microsecondsPerSecond;
      for (var i = 0; i < 50; i++) {
        final jittered = policy.delayForAttempt(attempt).inMicroseconds;
        expect(jittered, greaterThanOrEqualTo((base * 0.8).round()));
        expect(jittered, lessThanOrEqualTo((base * 1.2).round()));
      }
    }
  });

  test('jitter never exceeds maxDelay', () {
    final policy = ReconnectPolicy(
      initialDelay: const Duration(seconds: 20),
      multiplier: 2,
      maxDelay: const Duration(seconds: 30),
      random: Random(11),
    );
    for (var i = 0; i < 50; i++) {
      expect(
        policy.delayForAttempt(3).inMicroseconds,
        lessThanOrEqualTo(const Duration(seconds: 30).inMicroseconds),
      );
    }
  });

  test('jitterRatio: 0 is deterministic', () {
    const policy = ReconnectPolicy(
      initialDelay: Duration(milliseconds: 100),
      jitterRatio: 0,
    );
    expect(policy.delayForAttempt(2), policy.delayForAttempt(2));
  });

  test('retry budget is bounded', () {
    const policy = ReconnectPolicy(maxAttempts: 2);
    expect(policy.shouldAttempt(1), isTrue);
    expect(policy.shouldAttempt(2), isTrue);
    expect(policy.shouldAttempt(3), isFalse);
    expect(policy.shouldAttempt(0), isFalse);
  });
}
