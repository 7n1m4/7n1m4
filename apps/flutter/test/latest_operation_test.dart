// SPDX-License-Identifier: MIT

// Pure-Dart contract for LatestOperation<T>: only the newest generation may
// publish a result or an error, concurrent requests are single-flight, and
// disposal makes every late reply inert.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/core/async/latest_operation.dart';

void main() {
  test('stale results are dropped after invalidate', () async {
    final op = LatestOperation<String>();
    final first = Completer<String>();
    final second = Completer<String>();
    final results = <String>[];

    op.request(
      () => first.future,
      onResult: (value, gen) => results.add(value),
    );
    op.invalidate();
    op.request(
      () => second.future,
      onResult: (value, gen) => results.add(value),
    );

    first.complete('stale');
    await Future<void>.delayed(Duration.zero);
    expect(results, isEmpty);

    second.complete('fresh');
    await Future<void>.delayed(Duration.zero);
    expect(results, <String>['fresh']);
    op.dispose();
  });

  test(
    'single-flight coalesces concurrent work and replays the newest',
    () async {
      final op = LatestOperation<String>();
      final starts = <String>[];
      final first = Completer<String>();
      final second = Completer<String>();
      final results = <String>[];

      op.request(() {
        starts.add('first');
        return first.future;
      }, onResult: (value, gen) => results.add(value));
      op.request(() {
        starts.add('second');
        return second.future;
      }, onResult: (value, gen) => results.add(value));
      expect(starts, <String>['first']);

      first.complete('stale');
      await Future<void>.delayed(Duration.zero);
      expect(starts, <String>['first', 'second']);
      expect(results, isEmpty);

      second.complete('fresh');
      await Future<void>.delayed(Duration.zero);
      expect(results, <String>['fresh']);
      op.dispose();
    },
  );

  test('out-of-order stale error cannot overwrite a newer success', () async {
    final op = LatestOperation<String>();
    final errors = <Object>[];
    final results = <String>[];
    final first = Completer<String>();
    final second = Completer<String>();

    op.request(
      () => first.future,
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );
    op.request(
      () => second.future,
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );

    first.completeError(StateError('stale-error'));
    await Future<void>.delayed(Duration.zero);
    expect(errors, isEmpty);

    second.complete('fresh');
    await Future<void>.delayed(Duration.zero);
    expect(results, <String>['fresh']);
    expect(errors, isEmpty);
    op.dispose();
  });

  test('stale errors are dropped for a newer generation', () async {
    final op = LatestOperation<String>();
    final errors = <Object>[];
    final first = Completer<String>();

    op.request(
      () => first.future,
      onError: (error, stack, gen) => errors.add(error),
    );
    op.invalidate();
    first.completeError(StateError('stale'));
    await Future<void>.delayed(Duration.zero);
    expect(errors, isEmpty);

    final second = Completer<String>();
    op.request(
      () => second.future,
      onError: (error, stack, gen) => errors.add(error),
    );
    second.completeError(StateError('fresh'));
    await Future<void>.delayed(Duration.zero);
    expect(errors, hasLength(1));
    expect(errors.single.toString(), contains('fresh'));
    op.dispose();
  });

  test(
    'busy tracks the latest generation across invalidate and replay',
    () async {
      final transitions = <bool>[];
      final op = LatestOperation<int>(onBusyChange: transitions.add);
      final first = Completer<int>();
      final second = Completer<int>();

      op.request(() => first.future);
      expect(op.isBusy, isTrue);
      op.invalidate();
      expect(op.isBusy, isFalse);
      op.request(() => second.future);
      expect(op.isBusy, isFalse);

      first.complete(1);
      await Future<void>.delayed(Duration.zero);
      expect(op.isBusy, isTrue);
      second.complete(2);
      await Future<void>.delayed(Duration.zero);
      expect(op.isBusy, isFalse);
      expect(transitions, <bool>[true, false, true, false]);
      op.dispose();
    },
  );

  test('dispose drops late results and errors and stops new work', () async {
    final op = LatestOperation<String>();
    final results = <String>[];
    final errors = <Object>[];
    final held = Completer<String>();

    op.request(
      () => held.future,
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );
    expect(op.isBusy, isTrue);
    op.dispose();
    expect(op.isActive, isFalse);
    expect(op.isBusy, isFalse);

    held.complete('late');
    await Future<void>.delayed(Duration.zero);
    expect(results, isEmpty);
    expect(errors, isEmpty);

    var started = false;
    await op.request(() async {
      started = true;
      return 'ignored';
    }, onResult: (value, gen) => results.add(value));
    expect(started, isFalse);
    expect(results, isEmpty);
  });

  test('guard runs only for the current generation', () {
    final op = LatestOperation<int>();
    final initial = op.generation;
    var runs = 0;

    op.guard(initial, () => runs++);
    expect(runs, 1);
    op.invalidate();
    op.guard(initial, () => runs++);
    expect(runs, 1);
    op.guard(op.generation, () => runs++);
    expect(runs, 2);
    op.dispose();
    op.guard(op.generation, () => runs++);
    expect(runs, 2);
  });

  test('onStart carries the task generation for a coalesced replay', () async {
    final op = LatestOperation<int>();
    final started = <int>[];
    final first = Completer<int>();
    final second = Completer<int>();

    op.request(
      () => first.future,
      onStart: (gen) => op.guard(gen, () => started.add(gen)),
    );
    op.request(
      () => second.future,
      onStart: (gen) => op.guard(gen, () => started.add(gen)),
    );
    // Invalidate before the replay starts: the queued task's generation is
    // already stale when its onStart fires, so its guarded write is dropped.
    op.invalidate();

    first.complete(1);
    await Future<void>.delayed(Duration.zero);
    expect(started, <int>[1]);

    second.complete(2);
    await Future<void>.delayed(Duration.zero);
    expect(started, <int>[1]);
    op.dispose();
  });

  // 2026-11-29: invalidate must settle a held queued request instead of
  // leaving its future pending until a stale replay finally wakes up.
  test('invalidate cancels a held queued request', () async {
    final op = LatestOperation<String>();
    final held = Completer<String>();
    var queuedStarted = false;
    var queuedDone = false;

    op.request(() => held.future);
    final queued = op.request(() {
      queuedStarted = true;
      return Future<String>.value('queued');
    });
    queued.whenComplete(() {
      queuedDone = true;
    });

    op.invalidate();
    await Future<void>.delayed(Duration.zero);
    expect(queuedDone, isTrue);
    expect(queuedStarted, isFalse);

    held.complete('held');
    await Future<void>.delayed(Duration.zero);
    expect(queuedStarted, isFalse);
    op.dispose();
  });

  // 2026-11-29: cancelling a held queue must not swallow a fresh request.
  test(
    'invalidate then a fresh request publishes only the fresh result',
    () async {
      final op = LatestOperation<String>();
      final held = Completer<String>();
      final fresh = Completer<String>();
      final results = <String>[];
      var queuedStarted = false;

      op.request(
        () => held.future,
        onResult: (value, gen) => results.add(value),
      );
      final queued = op.request(() {
        queuedStarted = true;
        return Future<String>.value('queued');
      }, onResult: (value, gen) => results.add(value));

      op.invalidate();
      final latest = op.request(
        () => fresh.future,
        onResult: (value, gen) => results.add(value),
      );
      expect(queuedStarted, isFalse);

      held.complete('held');
      await Future<void>.delayed(Duration.zero);
      expect(queuedStarted, isFalse);
      expect(results, isEmpty);

      fresh.complete('fresh');
      await Future<void>.delayed(Duration.zero);
      expect(results, <String>['fresh']);
      await queued;
      await latest;
      op.dispose();
    },
  );

  // 2026-11-29: dispose must settle a held queued request, stay idempotent,
  // and report no extra busy transitions.
  test(
    'dispose settles a held queued request without extra busy transitions',
    () async {
      final transitions = <bool>[];
      final op = LatestOperation<String>(onBusyChange: transitions.add);
      final held = Completer<String>();
      var queuedStarted = false;
      var queuedDone = false;

      op.request(() => held.future);
      final queued = op.request(() {
        queuedStarted = true;
        return Future<String>.value('queued');
      });
      queued.whenComplete(() {
        queuedDone = true;
      });

      op.dispose();
      op.dispose();
      await Future<void>.delayed(Duration.zero);
      expect(queuedDone, isTrue);
      expect(transitions, <bool>[true, false]);

      held.complete('held');
      await Future<void>.delayed(Duration.zero);
      expect(queuedStarted, isFalse);
      expect(transitions, <bool>[true, false]);
    },
  );

  test(
    'queued failure suppressed when a newer pending operation replaces it',
    () async {
      final op = LatestOperation<String>();
      final held = Completer<String>();
      final replacement = Completer<String>();
      final results = <String>[];
      final errors = <Object>[];
      var queuedStarted = false;

      final running = op.request(
        () => held.future,
        onResult: (value, gen) => results.add(value),
        onError: (error, stack, gen) => errors.add(error),
      );
      final queued = op.request(
        () {
          queuedStarted = true;
          return Future<String>.error(StateError('queued-failure'));
        },
        onResult: (value, gen) => results.add(value),
        onError: (error, stack, gen) => errors.add(error),
      );
      final latest = op.request(
        () => replacement.future,
        onResult: (value, gen) => results.add(value),
        onError: (error, stack, gen) => errors.add(error),
      );

      await queued;
      expect(queuedStarted, isFalse);
      expect(results, isEmpty);
      expect(errors, isEmpty);

      held.complete('held');
      replacement.complete('fresh');
      await running;
      await latest;
      expect(queuedStarted, isFalse);
      expect(results, <String>['fresh']);
      expect(errors, isEmpty);
      op.dispose();
    },
  );

  test('A current failure can request a retry from onError', () async {
    final op = LatestOperation<String>();
    final first = Completer<String>();
    final retry = Completer<String>();
    final results = <String>[];
    final errors = <Object>[];
    var retryStarts = 0;
    late final Future<void> retryFuture;

    final firstFuture = op.request(
      () => first.future,
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) {
        errors.add(error);
        retryFuture = op.request(
          () {
            retryStarts++;
            return retry.future;
          },
          onResult: (value, gen) => results.add(value),
          onError: (error, stack, gen) => errors.add(error),
        );
      },
    );

    first.completeError(StateError('offline'));
    await Future<void>.delayed(Duration.zero);

    expect(errors, hasLength(1));
    expect(errors.single.toString(), contains('offline'));
    expect(retryStarts, 1);
    expect(op.isBusy, isTrue);
    expect(results, isEmpty);

    retry.complete('fresh');
    await firstFuture;
    await retryFuture;
    expect(results, <String>['fresh']);
    expect(errors, hasLength(1));
    expect(op.isBusy, isFalse);
    op.dispose();
  });
}
