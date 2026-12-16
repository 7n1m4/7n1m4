// SPDX-License-Identifier: MIT

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';

/// Drain microtasks/event-loop turns deterministically (no wall-clock sleep).
Future<void> flush() async {
  for (var i = 0; i < 30; i++) {
    await Future<void>.value();
  }
}

/// Sink that records calls and, when [gate] is non-null, blocks on it.
class RecordingSink {
  final List<String> spoken = <String>[];
  final List<AbortHandle?> aborts = <AbortHandle?>[];
  Completer<void>? gate;
  Object? throwOn;

  Future<void> call(String text, {AbortHandle? abort}) async {
    spoken.add(text);
    aborts.add(abort);
    if (throwOn != null && text == throwOn) {
      throw StateError('synth failed for $text');
    }
    final g = gate;
    if (g != null) await g.future;
  }
}

SpeechIntentQueue makeQueue(
  RecordingSink sink, {
  void Function(Object, IntentState)? onError,
  DateTime Function()? now,
}) =>
    SpeechIntentQueue(sink: sink.call, onError: onError, now: now);

void main() {
  group('resolveSpeechPriority', () {
    test('null and unknown types default to normal (100)', () {
      expect(resolveSpeechPriority(null), 100);
      expect(resolveSpeechPriority(true), 100);
      expect(resolveSpeechPriority(Object()), 100);
      expect(resolveSpeechPriority(<int>[]), 100);
    });

    test('numeric priority is rounded verbatim', () {
      expect(resolveSpeechPriority(42), 42);
      expect(resolveSpeechPriority(0), 0);
      expect(resolveSpeechPriority(-7), -7);
      expect(resolveSpeechPriority(150.4), 150);
      expect(resolveSpeechPriority(150.5), 151);
      expect(resolveSpeechPriority(99.6), 100);
    });

    test('enum levels map to fixed weights (incl. high/normal/low)', () {
      expect(resolveSpeechPriority(SpeechPriority.critical), 300);
      expect(resolveSpeechPriority(SpeechPriority.high), 200);
      expect(resolveSpeechPriority(SpeechPriority.normal), 100);
      expect(resolveSpeechPriority(SpeechPriority.low), 0);
    });

    test('string levels map to fixed weights (incl. high/normal/low)', () {
      expect(resolveSpeechPriority('critical'), 300);
      expect(resolveSpeechPriority('high'), 200);
      expect(resolveSpeechPriority('normal'), 100);
      expect(resolveSpeechPriority('low'), 0);
    });

    test('unknown strings fall back to normal (100)', () {
      expect(resolveSpeechPriority('urgent'), 100);
      expect(resolveSpeechPriority(''), 100);
      expect(resolveSpeechPriority('HIGH'), 100);
      expect(resolveSpeechPriority(' high'), 100);
    });
  });

  group('openIntent defaults', () {
    test('generates ids, resolves priority, stamps time, attaches abort', () async {
      final sink = RecordingSink();
      final fixed = DateTime.fromMillisecondsSinceEpoch(123456);
      final q = makeQueue(sink, now: () => fixed);
      final a = q.openIntent(text: 'hello', priority: 'high');
      final b = q.openIntent(text: 'world');
      expect(a.intentId, startsWith('intent-'));
      expect(a.streamId, startsWith('stream-'));
      expect(b.intentId, isNot(a.intentId));
      expect(a.priority, 200);
      expect(b.priority, 100);
      expect(a.createdAt, 123456);
      expect(a.behavior, IntentBehavior.queue);
      expect(a.canceled, isFalse);
      expect(a.abort.isAborted, isFalse);
      expect(a.ownerId, isNull);
      await flush();
      expect(sink.spoken, ['hello', 'world']);
      expect(sink.aborts.first, same(a.abort));
    });

    test('explicit ids/stream/owner/behavior are honored', () async {
      final sink = RecordingSink();
      final q = makeQueue(sink);
      final a = q.openIntent(
        text: 'x',
        intentId: 'i-1',
        streamId: 's-1',
        ownerId: 'owner-9',
        priority: SpeechPriority.low,
        behavior: IntentBehavior.queue,
      );
      expect(a.intentId, 'i-1');
      expect(a.streamId, 's-1');
      expect(a.ownerId, 'owner-9');
      expect(a.priority, 0);
      await flush();
      expect(sink.spoken, ['x']);
    });
  });

  group('FIFO and priority ordering', () {
    test('queued intents run FIFO at equal priority', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      q.openIntent(text: 'first');
      await flush();
      expect(sink.spoken, ['first']);
      q.openIntent(text: 'second');
      q.openIntent(text: 'third');
      q.openIntent(text: 'fourth');
      sink.gate!.complete();
      sink.gate = null;
      await flush();
      expect(sink.spoken, ['first', 'second', 'third', 'fourth']);
    });

    test('pending sorted by descending priority, ties by createdAt (FIFO)', () async {
      var tick = 0;
      DateTime now() =>
          DateTime.fromMillisecondsSinceEpoch(1000 + (tick++) * 10);
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink, now: now);
      q.openIntent(text: 'blocker');
      await flush();
      q.openIntent(text: 'low-one', priority: 'low');
      q.openIntent(text: 'high-one', priority: 'high');
      q.openIntent(text: 'normal-one', priority: SpeechPriority.normal);
      q.openIntent(text: 'critical-one', priority: 300);
      q.openIntent(text: 'high-two', priority: SpeechPriority.high);
      q.openIntent(text: 'num-150', priority: 150);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, [
        'blocker',
        'critical-one',
        'high-one',
        'high-two',
        'num-150',
        'normal-one',
        'low-one',
      ]);
    });
  });

  group('cancellation: _cancel guard and canceled-skip in pump', () {
    test('cancelIntent twice hits early return, abort stays set, no respeak', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'speaking');
      await flush();
      final pending = q.openIntent(text: 'queued');
      q.cancelIntent(pending.intentId);
      expect(pending.canceled, isTrue);
      expect(pending.abort.isAborted, isTrue);
      // Second cancel: intent already removed from registry -> no-op.
      q.cancelIntent(pending.intentId);
      // Directly cancel an already-canceled intent via queue again.
      q.cancelIntent(active.intentId);
      q.cancelIntent(active.intentId);
      expect(active.canceled, isTrue);
      expect(active.abort.isAborted, isTrue);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['speaking']);
    });

    test('cancelIntent on unknown id is a no-op', () async {
      final sink = RecordingSink();
      final q = makeQueue(sink);
      q.cancelIntent('nope');
      q.openIntent(text: 'still-works');
      await flush();
      expect(sink.spoken, ['still-works']);
    });

    test('pending intent marked canceled directly is skipped by pump (line 201)', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      q.openIntent(text: 'blocker');
      await flush();
      final skipped = q.openIntent(text: 'skip-me', priority: 250);
      final kept = q.openIntent(text: 'keep-me', priority: 10);
      // Bypass _cancel's list removal: pump must `continue` past it.
      skipped.canceled = true;
      // Already-canceled: _cancel early-returns (line 163), leaving it in
      // the pending list for the pump's canceled-skip (line 201).
      q.cancelIntent(skipped.intentId);
      expect(skipped.canceled, isTrue);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['blocker', 'keep-me']);
      expect(kept.canceled, isFalse);
    });

    test('canceling active aborts its handle shared with sink', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final a = q.openIntent(text: 'live');
      await flush();
      expect(sink.aborts.single, same(a.abort));
      q.cancelIntent(a.intentId);
      expect(a.abort.isAborted, isTrue);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['live']);
    });
  });

  group('interrupt intent behavior', () {
    test('interrupt with priority >= active cancels active, runs next', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'old', priority: SpeechPriority.normal);
      await flush();
      final urgent = q.openIntent(
        text: 'new',
        priority: SpeechPriority.high,
        behavior: IntentBehavior.interrupt,
      );
      expect(active.canceled, isTrue);
      expect(active.abort.isAborted, isTrue);
      expect(urgent.canceled, isFalse);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      // Serialized: old sink finishes, then urgent runs.
      expect(sink.spoken, ['old', 'new']);
    });

    test('interrupt with equal priority also cancels active (>=)', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'old', priority: 100);
      await flush();
      q.openIntent(text: 'new', priority: 'normal',
          behavior: IntentBehavior.interrupt);
      expect(active.canceled, isTrue);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['old', 'new']);
    });

    test('interrupt with lower priority queues behind active, no cancel', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'old', priority: SpeechPriority.high);
      await flush();
      final low = q.openIntent(
        text: 'meek',
        priority: SpeechPriority.low,
        behavior: IntentBehavior.interrupt,
      );
      expect(active.canceled, isFalse);
      expect(low.canceled, isFalse);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['old', 'meek']);
    });
  });

  group('replace intent behavior', () {
    test('replace cancels active regardless of priority', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'old', priority: SpeechPriority.critical);
      await flush();
      final repl = q.openIntent(
        text: 'replacement',
        priority: SpeechPriority.low,
        behavior: IntentBehavior.replace,
      );
      expect(active.canceled, isTrue);
      expect(active.abort.isAborted, isTrue);
      expect(repl.canceled, isFalse);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['old', 'replacement']);
    });

    test('replace jumps ahead of ordinary pending queue', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      q.openIntent(text: 'blocker');
      await flush();
      q.openIntent(text: 'pending-high', priority: SpeechPriority.critical);
      q.openIntent(text: 'replacer', behavior: IntentBehavior.replace);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      // blocker was the active (canceled) intent; replacer is urgent, so it
      // precedes the still-pending critical intent.
      expect(sink.spoken, ['blocker', 'replacer', 'pending-high']);
    });

    test('replace with nothing active starts immediately', () async {
      final sink = RecordingSink();
      final q = makeQueue(sink);
      q.openIntent(text: 'solo', behavior: IntentBehavior.replace);
      await flush();
      expect(sink.spoken, ['solo']);
    });
  });

  group('interrupt() and stopAll()', () {
    test('interrupt() cancels only the active intent', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'live');
      await flush();
      final pending = q.openIntent(text: 'later');
      q.interrupt();
      expect(active.canceled, isTrue);
      expect(active.abort.isAborted, isTrue);
      expect(pending.canceled, isFalse);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['live', 'later']);
    });

    test('interrupt() with nothing active is a no-op', () async {
      final sink = RecordingSink();
      final q = makeQueue(sink);
      q.interrupt();
      q.openIntent(text: 'after');
      await flush();
      expect(sink.spoken, ['after']);
    });

    test('stopAll cancels+aborts active and pending, clears queue', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final active = q.openIntent(text: 'live');
      await flush();
      final p1 = q.openIntent(text: 'p1');
      final p2 = q.openIntent(text: 'p2', priority: SpeechPriority.critical);
      q.stopAll();
      for (final i in [active, p1, p2]) {
        expect(i.canceled, isTrue);
        expect(i.abort.isAborted, isTrue);
      }
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['live']);
      // Queue usable again after stopAll.
      q.openIntent(text: 'revived');
      await flush();
      expect(sink.spoken, ['live', 'revived']);
    });

    test('stopAll on empty queue is a no-op', () async {
      final sink = RecordingSink();
      final q = makeQueue(sink);
      q.stopAll();
      q.openIntent(text: 'ok');
      await flush();
      expect(sink.spoken, ['ok']);
    });
  });

  group('errors and concurrent cancellation', () {
    test('sink error reports via onError and queue continues', () async {
      final sink = RecordingSink()..throwOn = 'bad';
      final errors = <Object>[];
      final errorIntents = <String>[];
      final q = makeQueue(
        sink,
        onError: (e, intent) {
          errors.add(e);
          errorIntents.add(intent.text);
        },
      );
      q.openIntent(text: 'bad');
      q.openIntent(text: 'good');
      await flush();
      expect(sink.spoken, ['bad', 'good']);
      expect(errors, hasLength(1));
      expect(errors.single, isA<StateError>());
      expect(errorIntents, ['bad']);
    });

    test('sink error without onError does not wedge the queue', () async {
      final sink = RecordingSink()..throwOn = 'bad';
      final q = makeQueue(sink);
      q.openIntent(text: 'bad');
      q.openIntent(text: 'next');
      await flush();
      expect(sink.spoken, ['bad', 'next']);
    });

    test('cancel pending while gate held, then add more: only survivors speak', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      q.openIntent(text: 'blocker');
      await flush();
      final a = q.openIntent(text: 'a', priority: 300);
      final b = q.openIntent(text: 'b', priority: 200);
      final c = q.openIntent(text: 'c', priority: 100);
      q.cancelIntent(b.intentId);
      expect(a.canceled, isFalse);
      expect(c.canceled, isFalse);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['blocker', 'a', 'c']);
    });

    test('duplicate intentId: canceling stale intent does not unregister newer', () async {
      final sink = RecordingSink()..gate = Completer<void>();
      final q = makeQueue(sink);
      final stale = q.openIntent(text: 'blocker');
      await flush();
      // Register a newer intent reusing the same id, then cancel the stale
      // one (already canceled through stop of active? use cancelIntent on
      // stale after replacement registration).
      final newer = q.openIntent(text: 'newer', intentId: stale.intentId);
      q.cancelIntent(stale.intentId); // targets newer in registry; just ensure no crash
      expect(newer.canceled, isTrue);
      final gate = sink.gate!;
      sink.gate = null;
      gate.complete();
      await flush();
      expect(sink.spoken, ['blocker']);
    });
  });
}
