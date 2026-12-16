// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/core/async/latest_operation.dart';

void main() {
  group('LatestOperation', () {
    test('publishes result for the newest completed generation', () async {
      final op = LatestOperation<String>();
      final completer = Completer<String>();
      final published = <String>[];
      final started = <int>[];

      final future = op.request(
        () => completer.future,
        onStart: (gen) => started.add(gen),
        onResult: (value, gen) => published.add(value),
      );

      expect(op.generation, 1);
      expect(started, [1]);
      expect(op.isBusy, true);
      expect(op.isActive, true);

      completer.complete('hello');
      await future;

      expect(published, ['hello']);
      expect(op.isBusy, false);
      expect(op.isActive, true);
    });

    test('propagates error, stack trace, and generation for newest generation', () async {
      final op = LatestOperation<String>();
      final completer = Completer<String>();
      final errors = <Object>[];
      final stacks = <StackTrace>[];
      final gens = <int>[];

      final future = op.request(
        () => completer.future,
        onError: (error, stack, gen) {
          errors.add(error);
          stacks.add(stack);
          gens.add(gen);
        },
      );

      final error = StateError('boom');
      completer.completeError(error);
      await future;

      expect(errors, [error]);
      expect(gens, [1]);
      expect(stacks, isNotEmpty);
      expect(op.isBusy, false);
    });

    test('drops stale result and replays the queued latest request', () async {
      final op = LatestOperation<String>();
      final c1 = Completer<String>();
      final c2 = Completer<String>();
      final published = <String>[];
      final started = <int>[];

      op.request(
        () => c1.future,
        onStart: (gen) => started.add(gen),
        onResult: (value, gen) => published.add(value),
      );
      expect(op.generation, 1);
      expect(op.isBusy, true);
      expect(started, [1]);

      final f2 = op.request(
        () => c2.future,
        onStart: (gen) => started.add(gen),
        onResult: (value, gen) => published.add(value),
      );
      expect(op.generation, 2);
      // gen1 is now stale (not newest), gen2 is queued but not running.
      expect(op.isBusy, false);
      expect(started, [1]);

      c1.complete('stale');
      // gen1 finishes; gen2 starts as the chained queued work.
      await Future<void>.microtask(() {});
      await Future<void>.microtask(() {});
      expect(started, [1, 2]);
      expect(published, []); // 'stale' dropped; gen2 not done yet
      expect(op.isBusy, true);

      c2.complete('latest');
      await f2;
      expect(published, ['latest']);
      expect(op.isBusy, false);
      expect(op.isActive, true);
    });

    test('invalidate drops queued work and stamps running generation stale', () async {
      final op = LatestOperation<String>();
      final c1 = Completer<String>();
      final c2 = Completer<String>();
      final published = <String>[];

      final f1 = op.request(
        () => c1.future,
        onResult: (value, gen) => published.add(value),
      );
      op.request(() => c2.future, onResult: (value, gen) => published.add(value));
      expect(op.generation, 2);

      op.invalidate();
      expect(op.generation, 3);
      expect(op.isBusy, false);
      expect(op.isActive, true); // not disposed; still active

      c1.complete('stale');
      await f1; // gen1 finishes; result is stale (gen 1 != 3), gen2 was dropped
      expect(published, []);
      expect(op.isBusy, false);
    });

    test('guard runs action only while captured is newest generation', () async {
      final op = LatestOperation<String>();
      final completer = Completer<String>();
      final ran = <int>[];

      op.guard(0, () => ran.add(1)); // generation 0 is newest
      expect(ran, [1]);

      op.request(() => completer.future); // generation 1
      op.guard(0, () => ran.add(2)); // stale, must not run
      op.guard(1, () => ran.add(3)); // newest, runs
      expect(ran, [1, 3]);

      completer.complete('x');
      await Future<void>.microtask(() {});
      // generation is still 1; guard(1) still runs.
      op.guard(1, () => ran.add(4));
      expect(ran, [1, 3, 4]);

      op.dispose();
      op.guard(1, () => ran.add(5)); // disposed, must not run
      expect(ran, [1, 3, 4]);
    });

    test('dispose makes late results and queued work inert', () async {
      final op = LatestOperation<String>();
      final c1 = Completer<String>();
      final c2 = Completer<String>();
      final published = <String>[];

      op.request(() => c1.future, onResult: (value, gen) => published.add(value));
      op.request(() => c2.future, onResult: (value, gen) => published.add(value));
      expect(op.isActive, true);

      op.dispose();
      expect(op.isActive, false);
      expect(op.isBusy, false);

      c1.complete('stale');
      c2.complete('latest');
      await Future<void>.microtask(() {});
      expect(published, []);
    });

    test('request after dispose is a no-op returning a completed future', () async {
      final op = LatestOperation<String>();
      final completer = Completer<String>();
      final published = <String>[];

      op.dispose();
      expect(op.isActive, false);
      expect(op.generation, 0);

      final future = op.request(
        () => completer.future,
        onResult: (value, gen) => published.add(value),
      );
      expect(op.generation, 0); // no new generation created

      completer.complete('ignored');
      await future;
      expect(published, []);
    });

    test('onBusyChange notifies on start and finish flips', () async {
      final changes = <bool>[];
      final op = LatestOperation<String>(onBusyChange: changes.add);
      final completer = Completer<String>();

      final future = op.request(() => completer.future);
      expect(changes, [true]);
      expect(op.isBusy, true);

      completer.complete('ok');
      await future;
      expect(changes, [true, false]);
      expect(op.isBusy, false);
    });
  });
}
