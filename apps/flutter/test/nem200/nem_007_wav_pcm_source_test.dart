// SPDX-License-Identifier: MIT
// nem200: edge cases for WavPcmSource (fromBytes public API).

import 'dart:typed_data';

import 'package:anima_control/speech/wav_pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

Uint8List _fmt({
  int audioFormat = 1,
  int channels = 1,
  int sampleRate = 44100,
  int bitsPerSample = 16,
  int length = 16,
}) {
  final bd = ByteData(16);
  bd.setUint16(0, audioFormat, Endian.little);
  bd.setUint16(2, channels, Endian.little);
  bd.setUint32(4, sampleRate, Endian.little);
  bd.setUint32(8, sampleRate * channels * bitsPerSample ~/ 8, Endian.little);
  bd.setUint16(12, channels * bitsPerSample ~/ 8, Endian.little);
  bd.setUint16(14, bitsPerSample, Endian.little);
  return _chunk('fmt ', bd.buffer.asUint8List(), declaredLength: length);
}

Uint8List _chunk(String id, List<int> payload, {int? declaredLength}) {
  final out = BytesBuilder();
  out.add(id.codeUnits);
  final len = declaredLength ?? payload.length;
  final bd = ByteData(4)..setUint32(0, len, Endian.little);
  out.add(bd.buffer.asUint8List());
  out.add(payload);
  if (payload.length.isOdd) out.add([0]); // word-align pad
  return out.toBytes();
}

Uint8List _wav(List<Uint8List> chunks) {
  final body = BytesBuilder();
  for (final c in chunks) {
    body.add(c);
  }
  final head = ByteData(12);
  head.buffer.asUint8List().setAll(0, 'RIFF'.codeUnits);
  head.setUint32(4, 4 + body.length, Endian.little);
  head.buffer.asUint8List().setAll(8, 'WAVE'.codeUnits);
  return Uint8List.fromList([...head.buffer.asUint8List(), ...body.takeBytes()]);
}

List<int> _int16(List<int> v) {
  final bd = ByteData(v.length * 2);
  for (var i = 0; i < v.length; i++) {
    bd.setInt16(i * 2, v[i], Endian.little);
  }
  return bd.buffer.asUint8List();
}

Future<List<double>> _samples(WavPcmSource s) => s.open().toList();

void main() {
  group('valid synthetic RIFF/WAVE header parsing', () {
    test('stereo 16-bit: sampleRate, channels and interleaved samples', () async {
      // frames: (16384,-32768), (-8192,32767)
      final bytes = _wav([
        _fmt(channels: 2, sampleRate: 48000, bitsPerSample: 16),
        _chunk('data', _int16([16384, -32768, -8192, 32767])),
      ]);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 48000);
      expect(s.channels, 2);
      expect(await _samples(s), [
        closeTo(0.5, 1e-9),
        closeTo(-1.0, 1e-9),
        closeTo(-0.25, 1e-9),
        closeTo(32767 / 32768, 1e-9),
      ]);
    });

    test('8-bit unsigned PCM decodes with 128 offset', () async {
      final bytes = _wav([
        _fmt(bitsPerSample: 8, sampleRate: 8000),
        _chunk('data', [0, 128, 255]),
      ]);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 8000);
      expect(s.channels, 1);
      expect(await _samples(s), [
        closeTo(-1.0, 1e-9),
        0.0,
        closeTo(127 / 128, 1e-9),
      ]);
    });

    test('float32 (audioFormat 3) decodes natively', () async {
      final bd = ByteData(20);
      bd.setFloat32(0, -1.0, Endian.little);
      bd.setFloat32(4, 0.5, Endian.little);
      bd.setFloat32(8, 1.0, Endian.little);
      bd.setFloat32(12, -0.25, Endian.little);
      bd.setFloat32(16, 0.0, Endian.little);
      final bytes = _wav([
        _fmt(audioFormat: 3, bitsPerSample: 32, sampleRate: 16000),
        _chunk('data', bd.buffer.asUint8List()),
      ]);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 16000);
      expect(await _samples(s), [
        closeTo(-1.0, 1e-6),
        closeTo(0.5, 1e-6),
        closeTo(1.0, 1e-6),
        closeTo(-0.25, 1e-6),
        0.0,
      ]);
    });
  });

  group('truncated / invalid headers', () {
    test('under 12 bytes throws not-a-RIFF/WAVE', () {
      expect(
        () => WavPcmSource.fromBytes(Uint8List.fromList([0x52, 0x49, 0x46])),
        throwsA(isA<FormatException>().having(
            (e) => e.message, 'message', contains('RIFF/WAVE'))),
      );
    });

    test('bad RIFF magic throws FormatException', () {
      final bytes = Uint8List.fromList([
        ...'RIFX'.codeUnits,
        0,
        0,
        0,
        0,
        ...'WAVE'.codeUnits,
      ]);
      expect(() => WavPcmSource.fromBytes(bytes), throwsFormatException);
    });

    test('bad WAVE magic throws FormatException', () {
      final bytes = Uint8List.fromList([
        ...'RIFF'.codeUnits,
        0,
        0,
        0,
        0,
        ...'WAVX'.codeUnits,
      ]);
      expect(() => WavPcmSource.fromBytes(bytes), throwsFormatException);
    });

    test('fmt chunk declared length beyond file throws truncated', () {
      final bytes = _wav([
        _chunk('fmt ', [1, 2, 3, 4], declaredLength: 100),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having(
            (e) => e.message, 'message', contains('truncated'))),
      );
    });

    test('data chunk declared length beyond file throws truncated', () {
      final bytes = _wav([
        _fmt(),
        _chunk('data', _int16([1]), declaredLength: 100),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having(
            (e) => e.message, 'message', contains('truncated'))),
      );
    });
  });

  group('non-PCM format rejection', () {
    test('audioFormat 2 (non-PCM) throws unsupported', () {
      final bytes = _wav([
        _fmt(audioFormat: 2, bitsPerSample: 16),
        _chunk('data', _int16([1, 2])),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having((e) => e.message, 'message',
            allOf(contains('unsupported'), contains('format=2')))),
      );
    });

    test('audioFormat 6 (a-law) throws unsupported', () {
      final bytes = _wav([
        _fmt(audioFormat: 6, bitsPerSample: 8),
        _chunk('data', [0, 0, 0, 0]),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having((e) => e.message, 'message',
            allOf(contains('unsupported'), contains('format=6')))),
      );
    });

    test('float32 with bitsPerSample 16 throws unsupported', () {
      final bytes = _wav([
        _fmt(audioFormat: 3, bitsPerSample: 16),
        _chunk('data', _int16([1, 2])),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having((e) => e.message, 'message',
            allOf(contains('unsupported'), contains('format=3'), contains('bits=16')))),
      );
    });
  });

  group('extra chunks before data', () {
    test('unknown JUNK chunk before fmt/data is skipped', () async {
      final bytes = _wav([
        _chunk('JUNK', [9, 9, 9]),
        _fmt(channels: 2, sampleRate: 22050),
        _chunk('data', _int16([16384, -16384])),
      ]);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 22050);
      expect(s.channels, 2);
      expect(await _samples(s), [
        closeTo(0.5, 1e-9),
        closeTo(-0.5, 1e-9),
      ]);
    });

    test('odd-length extra chunk is skipped via pad byte', () async {
      final bytes = _wav([
        _chunk('PAD ', [1, 2, 3]),
        _fmt(),
        _chunk('data', _int16([16384, -16384])),
      ]);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 44100);
      expect(await _samples(s), [
        closeTo(0.5, 1e-9),
        closeTo(-0.5, 1e-9),
      ]);
    });

    test('truncated unknown chunk before fmt throws truncated', () {
      final bytes = _wav([
        _chunk('JUNK', [1, 2], declaredLength: 50),
        _fmt(),
        _chunk('data', _int16([0])),
      ]);
      expect(
        () => WavPcmSource.fromBytes(bytes),
        throwsA(isA<FormatException>().having(
            (e) => e.message, 'message', contains('truncated'))),
      );
    });
  });
}
