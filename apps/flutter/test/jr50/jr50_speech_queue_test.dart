// SPDX-License-Identifier: MIT

// airi-w17j: client-local speech intent queue. Covers the prepared-sink
// (concurrent synthesis, strict FIFO playback) and legacy opaque-sink
// (serialized) code paths, plus cancellation semantics.

import 'dart:async';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/speech.dart';

Future<void> _settle() async {
  for (var i = 0; i < 10; i++) {
    await Future<void>.delayed(Duration.zero);
  }
}

Future<void> _until(bool Function() condition,
    {Duration timeout = const Duration(seconds: 5)}) async {
  final stopwatch = Stopwatch()..start();
  while (!condition()) {
    await Future<void>.delayed(Duration.zero);
    if (stopwatch.elapsed > timeout) {
      throw TimeoutException('condition not met within $timeout', timeout);
    }
  }
}

/// A preparation sink whose synthesis and playback can be gated independently,
/// so synthesis completion can be reordered relative to enqueue order.
class _PreparedSink {
  final played = <String>[];
  final synthGates = <String, Completer<void>>{};
  final playGates = <String, Completer<void>>{};

  Future<SpeechPlayback> prepare(String text, {AbortHandle? abort}) async {
    final gate = synthGates[text];
    if (gate != null) await gate.future;
    return () async {
      played.add(text);
      final pg = playGates[text];
      if (pg != null) await pg.future;
    };
  }

  void releaseSynthesis(String text) => synthGates[text]?.complete();
  void releasePlayback(String text) => playGates[text]?.complete();
  void gateSynthesis(String text) => synthGates[text] = Completer<void>();
  void gatePlayback(String text) => playGates[text] = Completer<void>();
}

/// A legacy opaque sink: synthesis+playback combined in one call.
class _LegacySink {
  final calls = <String>[];
  final callGates = <String, Completer<void>>{};

  Future<void> call(String text, {AbortHandle? abort}) async {
    calls.add(text);
    final gate = callGates[text];
    if (gate != null) await gate.future;
  }

  void release(String text) => callGates[text]?.complete();
  void gate(String text) => callGates[text] = Completer<void>();
}

void main() {
  group('SpeechIntentQueue prepared (concurrent synthesis, strict FIFO playback)', () {
    test('out-of-order synthesis completion still plays in strict FIFO enqueue order', () async {
      final sink = _PreparedSink();
      final queue = SpeechIntentQueue.prepared(prepare: sink.prepare);

      sink.gateSynthesis('a');
      sink.gateSynthesis('b');
      sink.gateSynthesis('c');

      queue.openIntent(text: 'a');
      queue.openIntent(text: 'b');
      queue.openIntent(text: 'c');

      // b and c finish synthesizing first (out of order), a is still pending.
      sink.releaseSynthesis('b');
      sink.releaseSynthesis('c');
      await _settle();
      expect(sink.played, isEmpty);

      // releasing a now must still play a, b, c in enqueue order.
      sink.releaseSynthesis('a');
      await _until(() => sink.played.length == 3);
      expect(sink.played, <String>['a', 'b', 'c']);
    });

    test('failed preparation on item #2 does not deadlock item #3', () async {
      final sink = _PreparedSink();
      final errors = <Object>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: (text, {abort}) async {
          if (text == 'b') {
            throw Exception('preparation failed for b');
          }
          return sink.prepare(text, abort: abort);
        },
        onError: (error, intent) => errors.add(error),
      );

      queue.openIntent(text: 'a');
      queue.openIntent(text: 'b');
      queue.openIntent(text: 'c');

      await _until(() => sink.played.length == 2);
      expect(sink.played, <String>['a', 'c']);
      expect(errors, isNotEmpty);
    });

    test('stopAll aborts active playback and drops queued items', () async {
      final sink = _PreparedSink()..gatePlayback('a');
      final queue = SpeechIntentQueue.prepared(prepare: sink.prepare);

      final a = queue.openIntent(text: 'a');
      final b = queue.openIntent(text: 'b');
      final c = queue.openIntent(text: 'c');

      sink.releaseSynthesis('a');
      sink.releaseSynthesis('b');
      sink.releaseSynthesis('c');
      await _until(() => sink.played.contains('a'));

      queue.stopAll();

      expect(a.abort.isAborted, isTrue);
      expect(b.canceled, isTrue);
      expect(c.canceled, isTrue);
      expect(sink.played, <String>['a']);
      await _settle();
      expect(sink.played, <String>['a']);
    });

    test('interrupt preempts active playback cleanly', () async {
      final sink = _PreparedSink()..gatePlayback('a');
      final queue = SpeechIntentQueue.prepared(prepare: sink.prepare);

      final a = queue.openIntent(text: 'a');
      final b = queue.openIntent(text: 'b');

      sink.releaseSynthesis('a');
      sink.releaseSynthesis('b');
      await _until(() => sink.played.contains('a'));

      queue.interrupt();

      expect(a.abort.isAborted, isTrue);
      expect(b.canceled, isTrue);
      await _settle();
      expect(sink.played, <String>['a']);
    });

    test('playback receipts carry intent/text metadata in playback order', () async {
      final sink = _PreparedSink();
      final receipts = <SpeechPlaybackReceipt>[];
      final queue = SpeechIntentQueue.prepared(
        prepare: sink.prepare,
        onPlaybackReceipt: (r) => receipts.add(r),
      );

      final a = queue.openIntent(text: 'first');
      final b = queue.openIntent(text: 'second');
      final c = queue.openIntent(text: 'third');

      await _until(() => receipts.length == 3);
      expect(receipts.map((r) => r.text), <String>['first', 'second', 'third']);
      expect(receipts.map((r) => r.intentId),
          <String>[a.intentId, b.intentId, c.intentId]);
      expect(receipts.every((r) => r.aborted == false), isTrue);
    });
  });

  group('SpeechIntentQueue legacy opaque sink (strict serialization)', () {
    test('executes items strictly sequentially', () async {
      final sink = _LegacySink();
      final queue = SpeechIntentQueue(sink: sink.call);

      sink.gate('a');
      sink.gate('b');
      sink.gate('c');

      queue.openIntent(text: 'a');
      queue.openIntent(text: 'b');
      queue.openIntent(text: 'c');

      expect(sink.calls, <String>['a']);
      await _settle();
      expect(sink.calls, <String>['a']);

      sink.release('a');
      await _until(() => sink.calls.length == 2);
      expect(sink.calls, <String>['a', 'b']);

      sink.release('b');
      await _until(() => sink.calls.length == 3);
      expect(sink.calls, <String>['a', 'b', 'c']);
    });
  });
}
