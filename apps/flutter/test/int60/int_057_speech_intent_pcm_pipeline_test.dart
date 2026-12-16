// SPDX-License-Identifier: MIT

// Deterministic end-to-end tests for the client-local speech PCM pipeline:
// TtsChunker → SpeechIntentQueue → PcmPlayer (injected stub) + AmplitudeTap.
// No platform audio, no audioplayers_platform_interface, no daemon state.

import 'dart:async';
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/speech/amplitude_frame.dart';
import 'package:anima_control/speech/amplitude_tap.dart';
import 'package:anima_control/speech/pcm_player.dart';
import 'package:anima_control/speech/pcm_source.dart';
import 'package:anima_control/speech/speech_intent_queue.dart';
import 'package:anima_control/speech/tts_chunker.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

Future<void> _waitFor(bool Function() condition) async {
  for (var i = 0; i < 500 && !condition(); i++) {
    await _pump();
  }
  expect(condition(), isTrue, reason: 'pipeline did not reach expected state');
}

Uint8List _pcm16(String text) => Uint8List.view(
      Int16List.fromList(
        List.generate(text.length, (i) => text.codeUnitAt(i) % 1000 - 500),
      ).buffer,
    );

class _StubPlayer {
  final List<Uint8List> playedWav = <Uint8List>[];
  bool gated = false;

  Future<void> play(Uint8List wav) {
    playedWav.add(wav);
    return gated ? Future<void>.value() : Future<void>.value();
  }
}

class _Harness {
  _Harness() {
    stub = _StubPlayer();
    player = PcmPlayer(queuedPlay: stub.play);
    addTearDown(player.dispose);
  }

  late final _StubPlayer stub;
  late final PcmPlayer player;
  final List<String> sinkTexts = <String>[];
  final List<SpeechPlaybackReceipt> receipts = <SpeechPlaybackReceipt>[];
  final List<Object> errors = <Object>[];
  Completer<void>? sinkGate;

  SpeechIntentQueue queue({bool prepared = false}) {
    if (prepared) {
      return SpeechIntentQueue.prepared(
        prepare: _preparedSink,
        onPlaybackReceipt: receipts.add,
        onError: (Object error, IntentState intent) => errors.add(error),
        now: _FakeClock().next,
      );
    }
    return SpeechIntentQueue(
      sink: _sink,
      onPlaybackReceipt: receipts.add,
      onError: (Object error, IntentState intent) => errors.add(error),
      now: _FakeClock().next,
    );
  }

  Future<void> _sink(String text, {AbortHandle? abort}) async {
    sinkTexts.add(text);
    player.enqueue(_pcm16(text), sampleRate: 100);
    final gate = sinkGate;
    if (gate != null) await gate.future;
  }

  Future<SpeechPlayback> _preparedSink(String text, {AbortHandle? abort}) async {
    sinkTexts.add(text);
    player.enqueue(_pcm16(text), sampleRate: 100);
    final gate = sinkGate;
    if (gate != null) await gate.future;
    return () async {};
  }
}

SpeechPlaybackReceipt _receiptFor(_Harness h, String intentId) =>
    h.receipts.firstWhere((r) => r.intentId == intentId);

class _FakeClock {
  int _ms = 1000;
  DateTime next() => DateTime.fromMillisecondsSinceEpoch(_ms += 10);
}

void main() {
  group('TtsChunker sentence segmentation', () {
    test('splits multi-sentence text into ordered chunks', () {
      final chunker = TtsChunker(minChunkChars: 4);
      expect(
        chunker.push('Hello world. How are you? I am fine!'),
        <String>['Hello world.', 'How are you?', 'I am fine!'],
      );
      expect(chunker.flush(), isEmpty);

      final incomplete = TtsChunker(minChunkChars: 4);
      expect(
        incomplete.push('Hello world. How are you'),
        <String>['Hello world.'],
      );
      expect(incomplete.flush(), <String>['How are you']);
    });

    test('abbreviations and decimals never split; flush emits remainders', () {
      final chunker = TtsChunker();
      const preamble = 'The value is 3.14 and 2.71.';
      expect(chunker.push('$preamble Done.'), <String>[preamble]);
      expect(chunker.flush(), <String>['Done.']);
    });
  });

  group('SpeechIntentQueue + PcmPlayer pipeline', () {
    test('chunker chunks play through the queue in order', () async {
      final h = _Harness();
      final queue = h.queue();
      final chunker = TtsChunker(minChunkChars: 4);
      final chunks = <String>[];
      chunks.addAll(chunker.push('Hello world. How are you? I am fine!'));
      chunks.addAll(chunker.flush());
      expect(chunks, <String>['Hello world.', 'How are you?', 'I am fine!']);
      for (final chunk in chunks) {
        queue.openIntent(text: chunk);
      }
      await _waitFor(() => h.sinkTexts.length == chunks.length);
      expect(h.sinkTexts, chunks);
      expect(h.stub.playedWav.length, chunks.length);
      for (var i = 0; i < chunks.length; i++) {
        expect(h.stub.playedWav[i].sublist(44), _pcm16(chunks[i]));
      }
    });

    test('pending intents play priority descending then creation order', () async {
      final h = _Harness();
      final queue = h.queue();
      h.sinkGate = Completer<void>();
      queue.openIntent(text: 'low', priority: SpeechPriority.low);
      queue.openIntent(text: 'normal', priority: SpeechPriority.normal);
      queue.openIntent(text: 'high', priority: SpeechPriority.high);
      expect(h.sinkTexts, <String>['low']);
      h.sinkGate!.complete();
      await _waitFor(() => h.sinkTexts.length == 3);
      expect(h.sinkTexts, <String>['low', 'high', 'normal']);
    });

    test('interrupt preempts a lower-priority active intent', () async {
      final h = _Harness();
      final queue = h.queue();
      h.sinkGate = Completer<void>();
      final a = queue.openIntent(text: 'a', priority: SpeechPriority.low);
      expect(h.sinkTexts, <String>['a']);
      queue.openIntent(
        text: 'b',
        priority: SpeechPriority.high,
        behavior: IntentBehavior.interrupt,
      );
      expect(a.canceled, isTrue);
      expect(h.sinkTexts, <String>['a']);
      h.sinkGate!.complete();
      await _waitFor(() => h.sinkTexts.length == 2);
      expect(h.sinkTexts, <String>['a', 'b']);
      expect(_receiptFor(h, a.intentId).aborted, isTrue);
      expect(h.receipts.where((r) => r.intentId != a.intentId).length, 1);
      expect(_receiptFor(h, h.receipts.last.intentId).aborted, isFalse);
    });

    test('replace cancels an active intent regardless of priority', () async {
      final h = _Harness();
      final queue = h.queue();
      h.sinkGate = Completer<void>();
      final a = queue.openIntent(text: 'a', priority: SpeechPriority.high);
      queue.openIntent(
        text: 'b',
        priority: SpeechPriority.low,
        behavior: IntentBehavior.replace,
      );
      expect(a.canceled, isTrue);
      expect(h.sinkTexts, <String>['a']);
      h.sinkGate!.complete();
      await _waitFor(() => h.sinkTexts.length == 2);
      expect(h.sinkTexts, <String>['a', 'b']);
      expect(_receiptFor(h, a.intentId).aborted, isTrue);
    });

    test('stopAll cancels pending intents so none of them play', () async {
      final h = _Harness();
      final queue = h.queue();
      queue.openIntent(text: 'a');
      queue.openIntent(text: 'b');
      queue.openIntent(text: 'c');
      await _waitFor(() => h.sinkTexts.length == 1);
      expect(h.sinkTexts, <String>['a']);
      expect(h.stub.playedWav.length, 1);
      queue.stopAll();
      await _waitFor(() => h.sinkTexts.length == 1);
      expect(h.sinkTexts, <String>['a']);
      expect(h.stub.playedWav.length, 1);
    });

    test('cancelIntent removes one pending intent while others play', () async {
      final h = _Harness();
      final queue = h.queue();
      queue.openIntent(text: 'a');
      final c = queue.openIntent(text: 'c');
      queue.cancelIntent(c.intentId);
      await _waitFor(() => h.sinkTexts.length == 1);
      expect(h.sinkTexts, <String>['a']);
      expect(h.stub.playedWav.length, 1);
    });

    test('error recovery keeps playing later intents after a failure', () async {
      final h = _Harness();
      var failNext = true;
      Future<void> failingSink(String text, {AbortHandle? abort}) async {
        h.sinkTexts.add(text);
        if (failNext) {
          failNext = false;
          throw Exception('boom');
        }
        h.player.enqueue(_pcm16(text), sampleRate: 100);
      }
      final queue = SpeechIntentQueue(
        sink: failingSink,
        onPlaybackReceipt: h.receipts.add,
        onError: (Object error, IntentState intent) => h.errors.add(error),
        now: _FakeClock().next,
      );
      queue.openIntent(text: 'fails');
      queue.openIntent(text: 'ok');
      await _waitFor(() => h.sinkTexts.length == 2);
      expect(h.sinkTexts, <String>['fails', 'ok']);
      expect(h.errors.length, 1);
      expect(h.stub.playedWav.length, 1);
    });

    test('prepared path plays intents in order', () async {
      final h = _Harness();
      final queue = h.queue(prepared: true);
      queue.openIntent(text: 'a');
      queue.openIntent(text: 'b');
      queue.openIntent(text: 'c');
      await _waitFor(() => h.receipts.length == 3);
      expect(h.sinkTexts, <String>['a', 'b', 'c']);
      expect(h.receipts.length, 3);
    });
  });

  group('AmplitudeTap lip-sync frames', () {
    test('emits one level frame per window then a done frame', () async {
      final samples = List<double>.generate(20, (_) => 0.5);
      final source = MemoryPcmSource(
        sampleRate: 100,
        channels: 1,
        samples: samples,
      );
      final abort = AbortHandle();
      final tap = AmplitudeTap(source: source, abort: abort, windowMs: 50);
      final frames = <AmplitudeFrame>[];
      await for (final frame in tap.run()) {
        frames.add(frame);
      }
      // windowSamples = max(1, 100 * 50 ~/ 1000) = 5 -> 4 full windows.
      expect(frames.length, 5);
      final levels = frames.whereType<AmplitudeLevel>();
      expect(levels.length, 4);
      expect(levels.every((l) => l.level == 0.5), isTrue);
      expect(frames.last, isA<AmplitudeDone>());
      expect(tap.isDone, isTrue);
    });

    test('abort suppresses all levels and the done frame', () async {
      final abort = AbortHandle();
      abort.abort();
      final source = MemoryPcmSource(
        sampleRate: 100,
        channels: 1,
        samples: List<double>.filled(20, 0.5),
      );
      final tap = AmplitudeTap(source: source, abort: abort, windowMs: 50);
      final frames = <AmplitudeFrame>[];
      await for (final frame in tap.run()) {
        frames.add(frame);
      }
      expect(frames, isEmpty);
      expect(tap.isDone, isTrue);
    });
  });
}
