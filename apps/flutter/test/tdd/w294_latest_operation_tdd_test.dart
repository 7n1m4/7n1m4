// SPDX-License-Identifier: MIT

// TDD coverage for LatestOperation<T>, centred on the missed branch at
// latest_operation.dart:52 — `invalidate()` after `dispose()` must be a
// complete no-op (generation frozen, no busy notifications, no work
// resurrected) — plus rapid superseding, stale-vs-latest errors, dispose
// mid-flight with queued work, and idempotent disposal.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/core/async/latest_operation.dart';

void main() {
  // Line 52, idle case: a completed operation, disposed, then invalidated.
  test('invalidate after dispose is a no-op and freezes the generation', () async {
    final transitions = <bool>[];
    final op = LatestOperation<String>(onBusyChange: transitions.add);
    addTearDown(op.dispose);
    final results = <String>[];

    await op.request(() async => 'done', onResult: (value, gen) => results.add(value));
    expect(results, <String>['done']);
    expect(transitions, <bool>[true, false]);

    op.dispose();
    final frozen = op.generation;
    op.invalidate();
    op.invalidate();

    expect(op.isActive, isFalse);
    expect(op.isBusy, isFalse);
    expect(op.generation, frozen);
    expect(transitions, <bool>[true, false]);

    // The post-dispose invalidate must not resurrect the operation.
    var started = false;
    var guardRuns = 0;
    await op.request(() async {
      started = true;
      return 'ignored';
    }, onResult: (value, gen) => results.add(value));
    op.guard(op.generation, () => guardRuns++);

    expect(started, isFalse);
    expect(guardRuns, 0);
    expect(results, <String>['done']);
    expect(op.generation, frozen);
  });

  // Line 52, in-flight value case: dispose with a queued successor, then
  // invalidate; the late running reply and the queued work stay inert.
  test('invalidate after dispose with queued work drops the late value', () async {
    final transitions = <bool>[];
    final op = LatestOperation<String>(onBusyChange: transitions.add);
    addTearDown(op.dispose);
    final held = Completer<String>();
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
        return Future<String>.value('queued');
      },
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );
    // Superseding the running generation already flipped busy off.
    expect(transitions, <bool>[true, false]);

    op.dispose();
    final frozen = op.generation;
    op.invalidate();
    expect(op.generation, frozen);

    await queued; // Settled by dispose, not left pending.
    held.complete('late');
    await running;

    expect(queuedStarted, isFalse);
    expect(results, isEmpty);
    expect(errors, isEmpty);
    expect(op.isBusy, isFalse);
    expect(transitions, <bool>[true, false]);
  });

  // Line 52, in-flight error case: a late error arriving after
  // dispose+invalidate is dropped, not published.
  test('invalidate after dispose drops a late in-flight error', () async {
    final transitions = <bool>[];
    final op = LatestOperation<String>(onBusyChange: transitions.add);
    addTearDown(op.dispose);
    final held = Completer<String>();
    final errors = <Object>[];
    final results = <String>[];

    final running = op.request(
      () => held.future,
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );
    expect(op.isBusy, isTrue);

    op.dispose();
    op.invalidate();
    held.completeError(StateError('late-error'));
    await running;

    expect(errors, isEmpty);
    expect(results, isEmpty);
    expect(op.isBusy, isFalse);
    // Dispose is deliberately silent on busy; invalidate-after-dispose too.
    expect(transitions, <bool>[true]);
  });

  // Line 52 contrast: invalidate *before* dispose bumps the generation;
  // the same call *after* dispose must not.
  test('invalidate before dispose bumps generation, after dispose does not', () async {
    final op = LatestOperation<int>();
    addTearDown(op.dispose);
    final held = Completer<int>();
    final results = <int>[];

    final running = op.request(() => held.future, onResult: (value, gen) => results.add(value));
    final beforeInvalidate = op.generation;

    op.invalidate();
    expect(op.generation, beforeInvalidate + 1);
    expect(op.isBusy, isFalse);

    op.dispose();
    final frozen = op.generation;
    op.invalidate();
    op.invalidate();
    expect(op.generation, frozen);

    held.complete(7);
    await running;
    expect(results, isEmpty);
  });

  // Line 52 after an invalidate-settled queue: repeated dispose/invalidate
  // interleaving stays inert and fresh work is never started.
  test('dispose and invalidate-after-dispose settle a queued request once', () async {
    final transitions = <bool>[];
    final op = LatestOperation<String>(onBusyChange: transitions.add);
    addTearDown(op.dispose);
    final held = Completer<String>();
    final results = <String>[];
    var queuedStarted = false;

    final running = op.request(() => held.future, onResult: (value, gen) => results.add(value));
    final queued = op.request(() {
      queuedStarted = true;
      return Future<String>.value('queued');
    }, onResult: (value, gen) => results.add(value));

    op.invalidate();
    await queued; // Settled by invalidate, without ever starting.
    expect(queuedStarted, isFalse);

    op.dispose();
    final frozen = op.generation;
    op.invalidate();
    op.dispose();
    op.invalidate();
    expect(op.generation, frozen);
    expect(op.isActive, isFalse);

    var freshStarted = false;
    await op.request(() async {
      freshStarted = true;
      return 'fresh';
    }, onResult: (value, gen) => results.add(value));
    expect(freshStarted, isFalse);

    held.complete('held');
    await running;
    expect(results, isEmpty);
    expect(transitions, <bool>[true, false]);
  });

  // Rapid superseding: several requests while one flight is held coalesce
  // to a single replay of only the newest; superseded futures settle.
  test('rapid superseding replays only the newest queued request', () async {
    final transitions = <bool>[];
    final op = LatestOperation<int>(onBusyChange: transitions.add);
    addTearDown(op.dispose);
    final held = Completer<int>();
    final gate = Completer<int>();
    final starts = <int>[];
    final results = <int>[];

    final first = op.request(() {
      starts.add(1);
      return held.future;
    }, onResult: (value, gen) => results.add(value));
    final second = op.request(() {
      starts.add(2);
      return Future<int>.value(2);
    }, onResult: (value, gen) => results.add(value));
    final third = op.request(() {
      starts.add(3);
      return Future<int>.value(3);
    }, onResult: (value, gen) => results.add(value));
    final fourth = op.request(() {
      starts.add(4);
      return gate.future;
    }, onResult: (value, gen) => results.add(value));

    expect(starts, <int>[1]);
    await second;
    await third;
    expect(starts, <int>[1]);

    held.complete(1);
    // The outer _run awaits the replayed flight, so it cannot settle until
    // the gate opens; one zero-delay drains the microtask replay instead.
    await Future<void>.delayed(Duration.zero);
    expect(starts, <int>[1, 4]);
    expect(results, isEmpty); // Running reply was already superseded.

    gate.complete(4);
    await fourth;
    await first;
    expect(results, <int>[4]);
    expect(transitions, <bool>[true, false, true, false]);
  });

  // Errors: the superseded running failure is dropped; only the newest
  // queued generation's failure is published.
  test('superseded running error is dropped, latest queued error publishes', () async {
    final op = LatestOperation<String>();
    addTearDown(op.dispose);
    final held = Completer<String>();
    final gate = Completer<String>();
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
        return gate.future;
      },
      onResult: (value, gen) => results.add(value),
      onError: (error, stack, gen) => errors.add(error),
    );

    held.completeError(StateError('stale-error'));
    await Future<void>.delayed(Duration.zero);
    expect(queuedStarted, isTrue);
    expect(errors, isEmpty);
    expect(results, isEmpty);

    gate.completeError(StateError('latest-error'));
    await queued;
    await running;
    expect(results, isEmpty);
    expect(errors, hasLength(1));
    expect(errors.single.toString(), contains('latest-error'));
  });

  // Dispose mid-flight: a queued request whose work would fail must never
  // start, so its failure never materialises; dispose+invalidate (line 52)
  // in between changes nothing.
  test('dispose with a failing queued request never starts it', () async {
    final op = LatestOperation<String>();
    addTearDown(op.dispose);
    final held = Completer<String>();
    final errors = <Object>[];
    var queuedStarted = false;

    final running = op.request(
      () => held.future,
      onError: (error, stack, gen) => errors.add(error),
    );
    final queued = op.request(
      () {
        queuedStarted = true;
        return Future<String>.error(StateError('queued-failure'));
      },
      onError: (error, stack, gen) => errors.add(error),
    );

    op.dispose();
    op.invalidate();
    await queued;

    held.complete('held');
    await running;
    expect(queuedStarted, isFalse);
    expect(errors, isEmpty);
    expect(op.isBusy, isFalse);
  });

  // Dispose from inside onResult: a follow-up requested in the same
  // callback is queued while _run is still active, then dispose settles it
  // unstarted instead of replaying it.
  test('dispose inside onResult settles the follow-up queued there', () async {
    final op = LatestOperation<int>();
    addTearDown(op.dispose);
    final first = Completer<int>();
    final results = <int>[];
    var followStarted = false;
    late final Future<void> follow;

    final running = op.request(
      () => first.future,
      onResult: (value, gen) {
        results.add(value);
        follow = op.request(() {
          followStarted = true;
          return Future<int>.value(2);
        }, onResult: (followValue, followGen) => results.add(followValue));
        op.dispose();
      },
    );

    first.complete(1);
    await running;
    await follow;

    expect(results, <int>[1]);
    expect(followStarted, isFalse);
    expect(op.isActive, isFalse);
    expect(op.isBusy, isFalse);
  });

  // The non-disposing counterpart: a follow-up requested from onResult is
  // queued behind the finishing flight and then replayed.
  test('a follow-up requested from onResult replays after the flight ends', () async {
    final op = LatestOperation<int>();
    addTearDown(op.dispose);
    final first = Completer<int>();
    final gate = Completer<int>();
    final results = <int>[];
    late final Future<void> follow;

    final running = op.request(
      () => first.future,
      onResult: (value, gen) {
        results.add(value);
        follow = op.request(() => gate.future, onResult: (v, g) => results.add(v));
      },
    );

    first.complete(1);
    await Future<void>.delayed(Duration.zero);
    expect(results, <int>[1]);
    expect(op.isBusy, isTrue);

    gate.complete(2);
    await follow;
    await running;
    expect(results, <int>[1, 2]);
    expect(op.isBusy, isFalse);
  });

  // guard() interaction with line 52: neither the captured generation nor
  // the (frozen) current generation runs after dispose+invalidate.
  test('guard stays inert for captured and current generations after dispose+invalidate', () async {
    final op = LatestOperation<String>();
    addTearDown(op.dispose);
    final held = Completer<String>();
    var runs = 0;

    final running = op.request(() => held.future);
    final captured = op.generation;
    op.guard(captured, () => runs++);
    expect(runs, 1);

    op.dispose();
    op.invalidate();
    op.guard(captured, () => runs++);
    op.guard(op.generation, () => runs++);
    expect(runs, 1);

    held.complete('late');
    await running;
    expect(runs, 1);
  });

  // Nullable result values are real results (distinct from the internal
  // error sentinel), including after an invalidate/dispose cycle.
  test('nullable null results publish once, then invalidate-after-dispose blocks more', () async {
    final op = LatestOperation<int?>();
    addTearDown(op.dispose);
    final seen = <int?>[];

    await op.request(() async => null, onResult: (value, gen) => seen.add(value));
    expect(seen, <int?>[null]);

    op.dispose();
    op.invalidate();
    await op.request(() async => 3, onResult: (value, gen) => seen.add(value));
    expect(seen, <int?>[null]);
  });
}
