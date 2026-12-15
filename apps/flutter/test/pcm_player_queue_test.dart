// SPDX-License-Identifier: MIT
//
// PcmPlayer queue mode: sequential chaining with no stop-between chunks,
// and stopQueue generation guard. Driven through the injected queuedPlay
// hook so no platform audio device is touched.

import 'dart:async';
import 'dart:typed_data';


import 'package:anima_control/speech/pcm_player.dart';
import 'package:flutter_test/flutter_test.dart';

Future<void> _pump() => Future<void>.delayed(Duration.zero);

class _Recorder {
  final List<Uint8List> played = <Uint8List>[];
  final List<Completer<void>> gates = <Completer<void>>[];
  bool gated = false;

  Future<void> play(Uint8List wav) {
    played.add(wav);
    if (!gated) return Future<void>.value();
    final c = Completer<void>();
    gates.add(c);
    return c.future;
  }
}

Uint8List _pcm(int v) => Uint8List.fromList(<int>[v, 0, v, 0]);

void main() {
  group('PcmPlayer queue mode', () {
    test('plays chunks in order with no stop between', () async {
      final rec = _Recorder()..gated = false;
      final player = PcmPlayer(queuedPlay: rec.play);
      addTearDown(player.dispose);

      player.enqueue(_pcm(1));
      player.enqueue(_pcm(2));
      player.enqueue(_pcm(3));
      await _pump();
      await _pump();

      expect(rec.played.length, 3);
      // WAV payload after the 44-byte header carries the PCM bytes in order.
      expect(rec.played[0].sublist(44), _pcm(1));
      expect(rec.played[1].sublist(44), _pcm(2));
      expect(rec.played[2].sublist(44), _pcm(3));
      expect(player.queuedCount, 0);
      expect(player.isQueuePlaying, isFalse);
    });

    test('stopQueue clears pending chunks and generation-guard drops tail', () async {
      final rec = _Recorder()..gated = true;
      final player = PcmPlayer(queuedPlay: rec.play);
      addTearDown(player.dispose);

      player.enqueue(_pcm(9));
      player.enqueue(_pcm(8));
      player.enqueue(_pcm(7));
      await _pump();

      expect(rec.played.length, 1);
      expect(player.queuedCount, 2);

      await player.stopQueue();
      expect(player.queuedCount, 0);

      // Release the in-flight gated play; generation guard must not chain.
      for (final g in rec.gates) {
        if (!g.isCompleted) g.complete();
      }
      player.completeQueuedChunk();
      await _pump();
      await _pump();

      expect(rec.played.length, 1);
    });

    test('Stop drops queued audio before fresh playback', () async {
      final rec = _Recorder()..gated = true;
      final player = PcmPlayer(queuedPlay: rec.play);
      addTearDown(player.dispose);

      player.enqueue(_pcm(10)); // A: starts now, gated.
      player.enqueue(_pcm(20)); // B: queued behind A.
      await _pump();
      expect(rec.played.length, 1);
      expect(player.queuedCount, 1);

      await player.stopQueue();
      expect(player.queuedCount, 0);

      player.enqueue(_pcm(30)); // C: fresh generation must play.
      await _pump();
      expect(rec.played.length, 2);
      expect(rec.played[0].sublist(44), _pcm(10));
      expect(rec.played[1].sublist(44), _pcm(30));

      for (final g in rec.gates) {
        if (!g.isCompleted) g.complete();
      }
      await _pump();
      await _pump();
      expect(rec.played.length, 2);
      expect(player.queuedCount, 0);
    });

    test('A late playback failure leaves the fresh queue serialized', () async {
      final rec = _Recorder()..gated = true;
      final player = PcmPlayer(queuedPlay: rec.play);

      player.enqueue(_pcm(10));
      player.enqueue(_pcm(20));
      await player.stopQueue();
      player.enqueue(_pcm(30));
      player.enqueue(_pcm(40));
      await _pump();

      rec.gates[0].completeError(StateError('late failure'));
      await _pump();

      expect(rec.played.length, 2);
      expect(rec.played[0].sublist(44), _pcm(10));
      expect(rec.played[1].sublist(44), _pcm(30));
      expect(player.queuedCount, 1);
      expect(player.isQueuePlaying, isTrue);

      rec.gates[1].complete();
      await _pump();

      expect(rec.played.length, 3);
      expect(rec.played[2].sublist(44), _pcm(40));

      rec.gates[2].complete();
      await _pump();

      expect(player.queuedCount, 0);
      expect(player.isQueuePlaying, isFalse);
      await player.dispose();
    });

    test('empty or invalid chunks are dropped, never thrown', () async {
      final rec = _Recorder();
      final player = PcmPlayer(queuedPlay: rec.play);
      addTearDown(player.dispose);

      player.enqueue(Uint8List(0));
      player.enqueue(_pcm(1), sampleRate: 0);
      await _pump();
      expect(rec.played, isEmpty);
    });

    test('clearQueue drops pending tail but current chunk finishes', () async {
      final rec = _Recorder()..gated = true;
      final player = PcmPlayer(queuedPlay: rec.play);
      addTearDown(player.dispose);

      player.enqueue(_pcm(1));
      player.enqueue(_pcm(2));
      await _pump();
      expect(rec.played.length, 1);

      player.clearQueue();
      expect(player.queuedCount, 0);

      for (final g in rec.gates) {
        if (!g.isCompleted) g.complete();
      }
      await _pump();
      await _pump();
      expect(rec.played.length, 1);
    });
  });
}
