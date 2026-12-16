// SPDX-License-Identifier: MIT
import 'dart:typed_data';

import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

/// A 10-sample mono PCM16 chunk at 16 kHz with every sample equal to [sample].
/// RMS = |sample| / 32768, so [sample] maps 1:1 to a normalized level.
MicChunk _chunk({int sample = 0, int sampleRate = 16000}) {
  final pcm = Int16List(10)..fillRange(0, 10, sample);
  return MicChunk(
    pcm16Bytes: pcm.buffer.asUint8List(),
    sampleRate: sampleRate,
  );
}

VadGate _gate({
  double entryLevel = 0.05,
  double exitLevel = 0.01,
  Duration hangover = const Duration(milliseconds: 100),
  Duration preRoll = const Duration(milliseconds: 80),
  Duration? frameDuration,
}) =>
    VadGate(
      entryLevel: entryLevel,
      exitLevel: exitLevel,
      hangover: hangover,
      preRoll: preRoll,
      frameDuration: frameDuration,
    );

void main() {
  group('VadGate', () {
    test('initial state is silent and inactive', () {
      final gate = _gate(frameDuration: const Duration(milliseconds: 20));
      expect(gate.enabled, isTrue);
      expect(gate.filter(_chunk(sample: 0)), isEmpty);
      // still silent after several low-energy frames
      for (var i = 0; i < 10; i++) {
        expect(gate.filter(_chunk(sample: 0)), isEmpty);
      }
    });

    test('silent low-energy frames keep the gate closed', () {
      final gate = _gate(frameDuration: const Duration(milliseconds: 20));
      var forwarded = 0;
      for (var i = 0; i < 30; i++) {
        forwarded += gate.filter(_chunk(sample: 0)).length;
      }
      expect(forwarded, 0);
    });

    test('loud speech frames open the gate once threshold is met', () {
      final gate = _gate(frameDuration: const Duration(milliseconds: 20));
      // silence pre-roll is buffered, nothing forwarded
      for (var i = 0; i < 3; i++) {
        expect(gate.filter(_chunk(sample: 0)), isEmpty);
      }
      // loud frame clears entry level: pre-roll flushed plus the chunk
      final flush = gate.filter(_chunk(sample: 10000));
      expect(flush, isNotEmpty);
      expect(flush.length, greaterThan(1));
      // continued loud frames pass through singly
      expect(gate.filter(_chunk(sample: 10000)).length, 1);
    });

    test('short pause stays open during hangover, then closes after hangover', () {
      final gate = _gate(
        hangover: const Duration(milliseconds: 100),
        frameDuration: const Duration(milliseconds: 20),
      );
      expect(gate.filter(_chunk(sample: 10000)), isNotEmpty);
      // short pause (4 frames = 80 ms < 100 ms hangover) stays open
      for (var i = 0; i < 4; i++) {
        expect(gate.filter(_chunk(sample: 0)), isNotEmpty);
      }
      // further silence until hangover elapses closes the gate
      var closed = false;
      for (var i = 0; i < 12 && !closed; i++) {
        if (gate.filter(_chunk(sample: 0)).isEmpty) closed = true;
      }
      expect(closed, isTrue);
      // after close, silence is no longer forwarded
      expect(gate.filter(_chunk(sample: 0)), isEmpty);
    });

    test('reset() returns gate to clean initial silent state', () {
      final gate = _gate(
        hangover: const Duration(milliseconds: 100),
        frameDuration: const Duration(milliseconds: 20),
      );
      gate.filter(_chunk(sample: 10000)); // open
      for (var i = 0; i < 12; i++) {
        gate.filter(_chunk(sample: 0)); // drive past hangover to close
      }
      expect(gate.filter(_chunk(sample: 0)), isEmpty); // closed
      gate.reset();
      // behaves fresh again: silence buffered, then loud re-opens
      expect(gate.filter(_chunk(sample: 0)), isEmpty);
      expect(gate.filter(_chunk(sample: 10000)), isNotEmpty);
    });

    test('empty PCM frame does not throw', () {
      final gate = _gate(frameDuration: const Duration(milliseconds: 20));
      expect(
        () => gate.filter(MicChunk(pcm16Bytes: Uint8List(0), sampleRate: 16000)),
        returnsNormally,
      );
    });
  });
}
