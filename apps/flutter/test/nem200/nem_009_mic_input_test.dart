// SPDX-License-Identifier: MIT
// nem200: edge cases for MicChunk / pcm16Rms (mic_input.dart public API).

import 'dart:typed_data';

import 'package:anima_control/features/speech/vad_gate.dart';
import 'package:anima_control/speech/mic_input.dart';
import 'package:flutter_test/flutter_test.dart';

MicChunk chunk(List<int> samples,
    {int sampleRate = 16000, int channels = 1}) {
  final data = ByteData(samples.length * 2);
  for (var i = 0; i < samples.length; i++) {
    data.setInt16(i * 2, samples[i], Endian.little);
  }
  return MicChunk(
    pcm16Bytes: data.buffer.asUint8List(),
    sampleRate: sampleRate,
    channels: channels,
  );
}

void main() {
  group('MicChunk metadata', () {
    test('records sampleRate and channels', () {
      final c = chunk([0, 1000], sampleRate: 44100, channels: 2);
      expect(c.pcm16Bytes.lengthInBytes, 4);
      expect(c.sampleRate, 44100);
      expect(c.channels, 2);
    });

    test('defaults channels to 1', () {
      final c = chunk([0, 1000]);
      expect(c.channels, 1);
    });
  });

  group('pcm16Rms edge cases', () {
    test('empty PCM16 bytes returns 0', () {
      expect(pcm16Rms(chunk(<int>[])), 0);
    });

    test('silent chunk returns 0', () {
      expect(pcm16Rms(chunk(List<int>.filled(100, 0))), 0);
    });

    test('odd trailing byte is ignored (whole samples only)', () {
      final base = Uint8List.fromList([0x00, 0x40]); // 16384 little-endian
      final odd = Uint8List(3)..setAll(0, base);
      final c = MicChunk(
        pcm16Bytes: odd,
        sampleRate: 16000,
      );
      expect(pcm16Rms(c), closeTo(0.5, 1e-12));
    });

    test('full-scale int16 -32768 normalizes to 1.0', () {
      expect(pcm16Rms(chunk([-32768])), closeTo(1.0, 1e-12));
    });

    test('full-scale int16 32767 normalizes to just under 1.0', () {
      expect(pcm16Rms(chunk([32767])), closeTo(32767 / 32768, 1e-12));
    });

    test('single -1 sample normalizes to 1/32768', () {
      expect(pcm16Rms(chunk([-1])), closeTo(1 / 32768, 1e-12));
    });
  });

  group('NoopMicInput', () {
    test('start emits nothing and stop completes', () async {
      const input = NoopMicInput();
      final chunks = <MicChunk>[];
      await for (final c in input.start()) {
        chunks.add(c);
      }
      expect(chunks, isEmpty);
      await input.stop();
    });
  });
}
