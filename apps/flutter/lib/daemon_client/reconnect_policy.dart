// SPDX-License-Identifier: MIT

import 'dart:math';

/// Exponential-backoff schedule used when a previously authenticated
/// transport drops. No timers, no I/O — unit-testable in isolation.
///
/// Each computed delay is jittered by ±[jitterRatio] (default 20%) so a
/// fleet of clients that dropped together does not reconnect in lockstep.
/// Pass `jitterRatio: 0` for a fully deterministic schedule, or a seeded
/// [random] for reproducible jitter in tests.
class ReconnectPolicy {
  const ReconnectPolicy({
    this.initialDelay = const Duration(seconds: 1),
    this.multiplier = 2,
    this.maxDelay = const Duration(seconds: 30),
    this.maxAttempts = 5,
    this.jitterRatio = 0.2,
    this._random,
  }) : assert(multiplier >= 1, 'multiplier must be >= 1'),
       assert(
         jitterRatio >= 0 && jitterRatio <= 1,
         'jitterRatio must be in [0, 1]',
       );

  final Duration initialDelay;
  final double multiplier;
  final Duration maxDelay;
  final int maxAttempts;

  /// Fractional jitter applied to every delay (±[jitterRatio]). 0 disables
  /// jitter; the result is always clamped to `[0, maxDelay]`.
  final double jitterRatio;
  final Random? _random;

  /// Delay before attempt [attempt] (1-based). Capped at [maxDelay].
  /// Applies ±[jitterRatio] unless [jitterRatio] is zero.
  Duration delayForAttempt(int attempt) {
    final base = _baseDelay(attempt);
    if (jitterRatio <= 0) return base;
    final random = _random ?? Random();
    final jitter = (random.nextDouble() * 2 - 1) * jitterRatio;
    final jittered = (base.inMicroseconds * (1 + jitter)).round();
    final clamped = jittered < 0
        ? 0
        : (jittered > maxDelay.inMicroseconds
              ? maxDelay.inMicroseconds
              : jittered);
    return Duration(microseconds: clamped);
  }

  /// Deterministic (unjittered) schedule, capped at [maxDelay].
  Duration _baseDelay(int attempt) {
    if (attempt <= 1) {
      return initialDelay > maxDelay ? maxDelay : initialDelay;
    }
    final factor = multiplier == 1 ? 1.0 : _pow(multiplier, attempt - 1);
    final micros = initialDelay.inMicroseconds * factor;
    if (micros >= maxDelay.inMicroseconds) return maxDelay;
    return Duration(microseconds: micros.round());
  }

  /// False once the bounded retry budget is exhausted.
  bool shouldAttempt(int attempt) => attempt >= 1 && attempt <= maxAttempts;

  static double _pow(double base, int exponent) {
    var result = 1.0;
    for (var i = 0; i < exponent; i++) {
      result *= base;
    }
    return result;
  }
}
