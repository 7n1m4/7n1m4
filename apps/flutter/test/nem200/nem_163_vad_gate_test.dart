// SPDX-License-Identifier: MIT
// nem200: deterministic edge-case tests for VadGate (vad_gate.dart public API).

import 'dart:typed_data';

import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

MicChunk chunk(int sample, {int sampleRate = 16000, int channels = 1}) {
  final data = ByteData(2);
  data.setInt16(0, sample, Endian.little);
  return MicChunk(
    pcm16Bytes: data.buffer.asUint8List(),
    sampleRate: sampleRate,
    channels: channels,
  );
}

VadGate gate({
  required double entryLevel,
  required double exitLevel,
  Duration? frameDuration,
}) =>
    VadGate(
      entryLevel: entryLevel,
      exitLevel: exitLevel,
      hangover: kVadHangover,
      preRoll: kVadPreRoll,
      frameDuration: frameDuration,
    );

void main() {
  group('pcm16Rms edge cases', () {
    test('silence, saturated, and single-sample RMS are deterministic', () {
      expect(pcm16Rms(chunk(0)), 0);
      expect(pcm16Rms(chunk(32767)), closeTo(32767 / 32768, 1e-12));
      expect(pcm16Rms(chunk(-32768)), 1.0);
      expect(pcm16Rms(chunk(-1)), closeTo(1 / 32768, 1e-12));
    });

    test('odd trailing byte is ignored, whole samples only', () {
      final base = Uint8List.fromList([0x00, 0x40]); // 16384 little-endian
      final odd = Uint8List(3)..setAll(0, base);
      final c = MicChunk(pcm16Bytes: odd, sampleRate: 16000);
      expect(pcm16Rms(c), closeTo(16384 / 32768, 1e-12));
    });
  });

  group('silence/speech threshold transitions', () {
    test('silence below entry never passes and is buffered', () {
      final g = gate(
        entryLevel: 0.06,
        exitLevel: 0.02,
        frameDuration: const Duration(milliseconds: 20),
      );
      expect(g.enabled, isTrue);
      for (var i = 0; i < 5; i++) {
        expect(g.filter(chunk(0)), isEmpty);
      }
    });

    test('speech onset flushes pre-roll buffer then the chunk', () {
      final g = gate(
        entryLevel: 0.06,
        exitLevel: 0.02,
        frameDuration: const Duration(milliseconds: 20),
      );
      final pre1 = chunk(0);
      final pre2 = chunk(0);
      g.filter(pre1);
      g.filter(pre2);
      final spoken = chunk(32767); // RMS ~1.0 >= 0.06
      final out = g.filter(spoken);
      expect(out, [pre1, pre2, spoken]);
    });

    test('hysteresis: frames between exit and entry keep passing in speech', () {
      final g = gate(
        entryLevel: 0.06,
        exitLevel: 0.02,
        frameDuration: const Duration(milliseconds: 20),
      );
      final loud = chunk(32767); // RMS ~1.0 >= entry, enters speech
      final mid = chunk(1000); // RMS ~0.03, between exit (0.02) and entry (0.06)
      expect(g.filter(loud), [loud]);
      for (var i = 0; i < 5; i++) {
        expect(g.filter(mid), [mid]); // keeps passing (rms >= exitLevel)
      }
    });
  });

  group('hangover timing', () {
    test('gate closes only after silence strictly greater than hangover', () {
      const frame = Duration(milliseconds: 20); // 20 frames == 400ms hangover
      final g = gate(
        entryLevel: 0.06,
        exitLevel: 0.02,
        frameDuration: frame,
      );
      final loud = chunk(32767);
      expect(g.filter(loud), [loud]); // enter speech

      // 20 silence frames = 400ms == hangover: still open, each passes
      for (var i = 0; i < 20; i++) {
        expect(g.filter(chunk(0)), isNotEmpty);
      }
      // 21st frame = 420ms > hangover: gate closes, returns empty
      expect(g.filter(chunk(0)), isEmpty);

      // gate is closed: a new speech onset flushes the held pre-roll chunk
      final out = g.filter(loud);
      expect(out.length, 2); // held silence chunk + new speech chunk
    });

    test('disabled gate passes every chunk through', () {
      final g = VadGate.disabled();
      expect(g.enabled, isFalse);
      final c = chunk(32767);
      for (var i = 0; i < 5; i++) {
        expect(g.filter(c), [c]);
      }
    });
  });

  group('fromSettings factory', () {
    test('maps threshold 0.6 to entry 0.06 / exit 0.02', () {
      final g = VadGate.fromSettings({'vadThreshold': 0.6, 'detectionMode': 'vad'});
      expect(g.entryLevel, closeTo(0.06, 1e-9));
      expect(g.exitLevel, closeTo(0.02, 1e-9));
      expect(g.enabled, isTrue);
    });

    test('manual mode, null, out-of-range, and non-numeric thresholds disable the gate', () {
      expect(VadGate.fromSettings(null).enabled, isFalse);
      expect(VadGate.fromSettings({'detectionMode': 'manual'}).enabled, isFalse);
      expect(VadGate.fromSettings({'vadThreshold': 0.0}).enabled, isFalse);
      expect(VadGate.fromSettings({'vadThreshold': 1.5}).enabled, isFalse);
      expect(VadGate.fromSettings({'vadThreshold': 'nope'}).enabled, isFalse);
    });
  });

  group('reset', () {
    test('reset clears pre-roll and speech state so onset behaves fresh', () {
      final g = gate(
        entryLevel: 0.06,
        exitLevel: 0.02,
        frameDuration: const Duration(milliseconds: 20),
      );
      final loud = chunk(32767);
      g.filter(chunk(0)); // buffer a pre-roll chunk
      g.filter(loud); // enter speech, flushes [silence, loud]
      g.reset();
      // after reset, no stale pre-roll: onset returns only the speech chunk
      expect(g.filter(loud), [loud]);
    });
  });
}
