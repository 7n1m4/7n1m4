// SPDX-License-Identifier: MIT

// Deterministic async integration coverage of `LatestOperation<T>` queue
// semantics across multiple `Completer`s: superseding stale requests, error
// isolation between generations, sequential queueing (a queued request replays
// once the running one ends), and cancellation via invalidate/dispose.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/core/async/latest_operation.dart';

void main() {
  group('int60_latest_operation_queue', () {
    test(
      'a later request supersedes a stale in-flight request and replays only the fresh result',
      () async {
        final op = LatestOperation<String>();
        final stale = Completer<String>();
        final fresh = Completer<String>();
        final results = <String>[];

        final running = op.request(
          () => stale.future,
          onResult: (value, gen) => results.add(value),
        );
        final superseding = op.request(
          () => fresh.future,
          onResult: (value, gen) => results.add(value),
        );

        // Only the first work started; the second replaced the queued slot.
        expect(op.generation, 2);

        stale.complete('stale');
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);

        fresh.complete('fresh');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['fresh']);

        await running;
        await superseding;
        op.dispose();
      },
    );

    test(
      'an error from a superseded generation is isolated and never reported',
      () async {
        final op = LatestOperation<String>();
        final failing = Completer<String>();
        final fresh = Completer<String>();
        final errors = <Object>[];
        final results = <String>[];

        op.request(
          () => failing.future,
          onError: (error, stack, gen) => errors.add(error),
          onResult: (value, gen) => results.add(value),
        );
        op.request(
          () => fresh.future,
          onError: (error, stack, gen) => errors.add(error),
          onResult: (value, gen) => results.add(value),
        );

        failing.completeError(StateError('superseded-error'));
        await Future<void>.delayed(Duration.zero);
        expect(errors, isEmpty);
        expect(results, isEmpty);

        fresh.complete('fresh');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['fresh']);
        expect(errors, isEmpty);

        op.dispose();
      },
    );

    test(
      'errors are not shared across generations: a newer generation fails independently',
      () async {
        final op = LatestOperation<String>();
        final first = Completer<String>();
        final second = Completer<String>();
        final errors = <Object>[];
        final results = <String>[];

        // gen1 runs, gen2 is queued (gen1 is already stale).
        op.request(
          () => first.future,
          onError: (error, stack, gen) => errors.add(error),
          onResult: (value, gen) => results.add(value),
        );
        op.request(
          () => second.future,
          onError: (error, stack, gen) => errors.add(error),
          onResult: (value, gen) => results.add(value),
        );

        // gen1 completes but is stale: its success is dropped, gen2 starts.
        first.complete('first-ok');
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);
        expect(errors, isEmpty);

        // gen2 is now the running, current generation: its error publishes.
        second.completeError(StateError('second-fail'));
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);
        expect(errors, hasLength(1));
        expect(errors.single.toString(), contains('second-fail'));

        op.dispose();
      },
    );

    test(
      'sequential queueing replays the queued request once the running work ends',
      () async {
        final op = LatestOperation<String>();
        final results = <String>[];
        final started = <String>[];
        final first = Completer<String>();
        final second = Completer<String>();

        // gen1 runs; gen2 is queued and becomes current immediately.
        op.request(() {
          started.add('first');
          return first.future;
        }, onResult: (value, gen) => results.add(value));
        op.request(() {
          started.add('second');
          return second.future;
        }, onResult: (value, gen) => results.add(value));

        expect(started, <String>['first']);
        expect(op.generation, 2);

        // gen1 completes stale: its result is dropped, gen2 starts running.
        first.complete('first');
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);
        expect(started, <String>['first', 'second']);

        // gen2 is now current: its result publishes.
        second.complete('second');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['second']);

        op.dispose();
      },
    );

    test(
      'a queued newer request supersedes an older queued request before either runs',
      () async {
        final op = LatestOperation<String>();
        final results = <String>[];
        final held = Completer<String>();
        final middle = Completer<String>();
        final latest = Completer<String>();
        var middleStarted = false;

        op.request(() => held.future);
        op.request(() {
          middleStarted = true;
          return middle.future;
        }, onResult: (value, gen) => results.add(value));
        op.request(
          () => latest.future,
          onResult: (value, gen) => results.add(value),
        );

        expect(middleStarted, isFalse);
        expect(op.generation, 3);

        held.complete('held');
        await Future<void>.delayed(Duration.zero);
        // middle was superseded by latest before it ever ran.
        expect(middleStarted, isFalse);
        expect(results, isEmpty);

        latest.complete('latest');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['latest']);

        op.dispose();
      },
    );

    test(
      'invalidate cancels a held queued request and its future completes',
      () async {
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
        expect(op.isBusy, isFalse);

        op.dispose();
      },
    );

    test(
      'invalidate followed by a fresh request publishes only the fresh result',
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
        op.request(() {
          queuedStarted = true;
          return Future<String>.value('queued');
        }, onResult: (value, gen) => results.add(value));

        op.invalidate();
        expect(queuedStarted, isFalse);

        final latest = op.request(
          () => fresh.future,
          onResult: (value, gen) => results.add(value),
        );

        held.complete('held');
        await Future<void>.delayed(Duration.zero);
        expect(queuedStarted, isFalse);
        expect(results, isEmpty);

        fresh.complete('fresh');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['fresh']);

        await latest;
        op.dispose();
      },
    );

    test(
      'dispose makes late results, queued work, and new requests inert',
      () async {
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

        // dispose is idempotent.
        op.dispose();
        op.dispose();
      },
    );

    test(
      'guard runs an action only while the captured generation is current',
      () {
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
      },
    );

    test(
      'onStart fires once per generation that actually runs, including replays',
      () async {
        final op = LatestOperation<int>();
        final started = <int>[];
        final first = Completer<int>();
        final second = Completer<int>();

        op.request(
          () => first.future,
          onStart: (gen) => started.add(gen),
        );
        op.request(
          () => second.future,
          onStart: (gen) => started.add(gen),
        );
        expect(started, <int>[1]);

        first.complete(1);
        await Future<void>.delayed(Duration.zero);
        expect(started, <int>[1, 2]);

        second.complete(2);
        await Future<void>.delayed(Duration.zero);
        expect(started, <int>[1, 2]);

        op.dispose();
      },
    );

    test(
      'a fresh request after a stale error still publishes its own result',
      () async {
        final op = LatestOperation<String>();
        final failing = Completer<String>();
        final fresh = Completer<String>();
        final errors = <Object>[];
        final results = <String>[];

        op.request(
          () => failing.future,
          onError: (error, stack, gen) => errors.add(error),
        );
        op.request(
          () => fresh.future,
          onResult: (value, gen) => results.add(value),
          onError: (error, stack, gen) => errors.add(error),
        );

        failing.completeError(StateError('stale-fail'));
        await Future<void>.delayed(Duration.zero);
        expect(errors, isEmpty);

        fresh.complete('fresh');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['fresh']);
        expect(errors, isEmpty);

        op.dispose();
      },
    );

    test(
      'multiple completers complete out of order but only the newest generation publishes',
      () async {
        final op = LatestOperation<String>();
        final results = <String>[];
        final a = Completer<String>();
        final b = Completer<String>();
        final c = Completer<String>();

        // gen1 runs (a); gen2 queued (b); gen3 queued supersedes gen2 (c).
        op.request(() => a.future, onResult: (value, gen) => results.add(value));
        op.request(() => b.future, onResult: (value, gen) => results.add(value));
        op.request(() => c.future, onResult: (value, gen) => results.add(value));

        // a completes stale: dropped, and c (gen3, current queued) starts.
        a.complete('a');
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);

        // b completes stale: b was superseded by c, nothing publishes.
        b.complete('b');
        await Future<void>.delayed(Duration.zero);
        expect(results, isEmpty);

        // c completes as the current generation: only c publishes.
        c.complete('c');
        await Future<void>.delayed(Duration.zero);
        expect(results, <String>['c']);

        op.dispose();
      },
    );
  });
}
