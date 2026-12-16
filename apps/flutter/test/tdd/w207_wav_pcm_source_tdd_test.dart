// SPDX-License-Identifier: MIT
import 'dart:io';
import 'dart:typed_data';

import 'package:anima_control/speech/wav_pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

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
  final payload = bd.buffer.asUint8List();
  return _chunk('fmt ', length >= 16 ? payload : payload.sublist(0, length),
      declaredLength: length < 16 ? null : null);
}

Uint8List _wav(List<Uint8List> chunks) {
  final body = BytesBuilder();
  for (final c in chunks) {
    body.add(c);
  }
  final head = ByteData(12);
  head.buffer.asUint8List().setAll(0, 'RIFF'.codeUnits);
  bdSetU32(head, 4, 4 + body.length);
  head.buffer.asUint8List().setAll(8, 'WAVE'.codeUnits);
  return Uint8List.fromList([...head.buffer.asUint8List(), ...body.takeBytes()]);
}

void bdSetU32(ByteData bd, int off, int v) => bd.setUint32(off, v, Endian.little);

Uint8List _wavOf({
  int audioFormat = 1,
  int channels = 1,
  int sampleRate = 44100,
  int bitsPerSample = 16,
  required List<int> data,
  bool includeFmt = true,
  bool includeData = true,
  int fmtLength = 16,
  List<Uint8List> prefixChunks = const [],
  bool dataBeforeFmt = false,
}) {
  final fmt = _fmt(
      audioFormat: audioFormat,
      channels: channels,
      sampleRate: sampleRate,
      bitsPerSample: bitsPerSample,
      length: fmtLength);
  final dataChunk = _chunk('data', data);
  final chunks = <Uint8List>[
    ...prefixChunks,
    if (dataBeforeFmt) ...[
      if (includeData) dataChunk,
      if (includeFmt) fmt,
    ] else ...[
      if (includeFmt) fmt,
      if (includeData) dataChunk,
    ],
  ];
  return _wav(chunks);
}

List<int> _int16(List<int> v) {
  final bd = ByteData(v.length * 2);
  for (var i = 0; i < v.length; i++) {
    bd.setInt16(i * 2, v[i], Endian.little);
  }
  return bd.buffer.asUint8List();
}

List<int> _int32(List<int> v, {List<int> trailing = const []}) {
  final bd = ByteData(v.length * 4);
  for (var i = 0; i < v.length; i++) {
    bd.setInt32(i * 4, v[i], Endian.little);
  }
  return [...bd.buffer.asUint8List(), ...trailing];
}

List<int> _f32(List<double> v, {List<int> trailing = const []}) {
  final bd = ByteData(v.length * 4);
  for (var i = 0; i < v.length; i++) {
    bd.setFloat32(i * 4, v[i], Endian.little);
  }
  return [...bd.buffer.asUint8List(), ...trailing];
}

List<int> _f64(List<double> v, {List<int> trailing = const []}) {
  final bd = ByteData(v.length * 8);
  for (var i = 0; i < v.length; i++) {
    bd.setFloat64(i * 8, v[i], Endian.little);
  }
  return [...bd.buffer.asUint8List(), ...trailing];
}

List<int> _int24(List<int> v, {List<int> trailing = const []}) {
  final out = <int>[];
  for (final x in v) {
    final u = x & 0xFFFFFF;
    out.addAll([u & 0xFF, (u >> 8) & 0xFF, (u >> 16) & 0xFF]);
  }
  return [...out, ...trailing];
}

Future<List<double>> _samples(WavPcmSource s) => s.open().toList();

void main() {
  group('header validation', () {
    test('rejects short, non-RIFF and non-WAVE inputs', () {
      expect(() => WavPcmSource.fromBytes(Uint8List.fromList([1, 2, 3])),
          throwsFormatException);
      final badRiff = Uint8List.fromList(
          [...'RIFX'.codeUnits, 0, 0, 0, 0, ...'WAVE'.codeUnits]);
      expect(() => WavPcmSource.fromBytes(badRiff),
          throwsA(isA<FormatException>()
              .having((e) => e.message, 'message', contains('RIFF'))));
      final badWave = Uint8List.fromList(
          [...'RIFF'.codeUnits, 0, 0, 0, 0, ...'WAVX'.codeUnits]);
      expect(() => WavPcmSource.fromBytes(badWave), throwsFormatException);
    });

    test('chunk bounds: declared length beyond file throws truncated', () {
      // fmt is valid, data header claims 100 bytes but only 4 follow.
      final bytes = _wav([
        _fmt(),
        _chunk('data', _int16([1, 2]), declaredLength: 100),
      ]);
      expect(
          () => WavPcmSource.fromBytes(bytes),
          throwsA(isA<FormatException>().having(
              (e) => e.message, 'message', contains('truncated'))));
    });

    test('chunk bounds: truncated unknown chunk also throws', () {
      final bytes = _wav([
        _chunk('JUNK', [1, 2], declaredLength: 50),
        _fmt(),
        _chunk('data', _int16([0])),
      ]);
      expect(() => WavPcmSource.fromBytes(bytes),
          throwsA(isA<FormatException>()
              .having((e) => e.message, 'message', contains('truncated'))));
    });

    test('short fmt chunk throws', () {
      for (final len in [0, 8, 15]) {
        final bytes = _wavOf(bitsPerSample: 16, data: _int16([0]), fmtLength: len);
        expect(() => WavPcmSource.fromBytes(bytes),
            throwsA(isA<FormatException>().having((e) => e.message, 'message',
                contains('short WAVE fmt'))),
            reason: 'fmt length $len');
      }
    });

    test('missing data, missing fmt, zero channels/sampleRate throw', () {
      expect(
          () => WavPcmSource.fromBytes(
              _wavOf(data: [], includeData: false)),
          throwsA(isA<FormatException>()
              .having((e) => e.message, 'message', contains('missing'))));
      expect(
          () => WavPcmSource.fromBytes(
              _wavOf(data: _int16([0]), includeFmt: false)),
          throwsFormatException);
      expect(
          () => WavPcmSource.fromBytes(
              _wavOf(data: _int16([0]), channels: 0)),
          throwsFormatException);
      expect(
          () => WavPcmSource.fromBytes(
              _wavOf(data: _int16([0]), sampleRate: 0)),
          throwsFormatException);
    });
  });

  group('chunk traversal', () {
    test('unknown odd-length chunk before fmt is skipped via pad byte', () async {
      final bytes = _wavOf(
        data: _int16([16384, -16384]),
        prefixChunks: [_chunk('JUNK', [9, 9, 9])],
      );
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.channels, 1);
      expect(await _samples(s), [closeTo(0.5, 1e-9), closeTo(-0.5, 1e-9)]);
    });

    test('data chunk before fmt chunk still decodes', () async {
      final bytes =
          _wavOf(data: _int16([8192]), dataBeforeFmt: true, sampleRate: 22050);
      final s = WavPcmSource.fromBytes(bytes);
      expect(s.sampleRate, 22050);
      expect(await _samples(s), [closeTo(0.25, 1e-9)]);
    });

    test('empty data chunk yields no samples', () async {
      final s = WavPcmSource.fromBytes(_wavOf(data: []));
      expect(await _samples(s), isEmpty);
    });

    test('trailing incomplete 16-bit sample is dropped', () async {
      final s = WavPcmSource.fromBytes(
          _wavOf(data: [..._int16([32767]), 0x7F])); // 3 bytes, odd -> pad
      final got = await _samples(s);
      expect(got.length, 1);
      expect(got.single, closeTo(32767 / 32768, 1e-9));
    });
  });

  group('PCM integer decoding', () {
    test('16-bit baseline incl. extremes', () async {
      final s = WavPcmSource.fromBytes(
          _wavOf(data: _int16([-32768, 0, 32767, 16384])));
      expect(await _samples(s), [
        closeTo(-1.0, 1e-9),
        0.0,
        closeTo(32767 / 32768, 1e-9),
        closeTo(0.5, 1e-9),
      ]);
    });

    test('8-bit unsigned: 0->-1, 128->0, 255->127/128', () async {
      final s = WavPcmSource.fromBytes(_wavOf(
        bitsPerSample: 8,
        data: [0, 128, 255, 64, 192],
      ));
      expect(await _samples(s), [
        closeTo(-1.0, 1e-9),
        0.0,
        closeTo(127 / 128, 1e-9),
        closeTo(-0.5, 1e-9),
        closeTo(0.5, 1e-9),
      ]);
    });

    test('24-bit incl. negative sign extension and trailing partial drop', () async {
      final s = WavPcmSource.fromBytes(_wavOf(
        bitsPerSample: 24,
        data: _int24([8388607, -8388608, 0, 4194304, -4194304],
            trailing: [0xAA, 0xBB]),
      ));
      expect(await _samples(s), [
        closeTo(8388607 / 8388608, 1e-9),
        closeTo(-1.0, 1e-9),
        0.0,
        closeTo(0.5, 1e-9),
        closeTo(-0.5, 1e-9),
      ]);
    });

    test('32-bit int incl. extremes and trailing partial drop', () async {
      final s = WavPcmSource.fromBytes(_wavOf(
        bitsPerSample: 32,
        data: _int32([-2147483648, 2147483647, 0, 1073741824, -1073741824],
            trailing: [1, 2]),
      ));
      expect(await _samples(s), [
        closeTo(-1.0, 1e-9),
        closeTo(2147483647 / 2147483648, 1e-9),
        0.0,
        closeTo(0.5, 1e-9),
        closeTo(-0.5, 1e-9),
      ]);
    });
  });

  group('float decoding (audioFormat 3)', () {
    test('float32 values and trailing partial drop', () async {
      final s = WavPcmSource.fromBytes(_wavOf(
        audioFormat: 3,
        bitsPerSample: 32,
        data: _f32([-1.0, 0.0, 0.5, 1.0, -0.25], trailing: [9, 9]),
      ));
      expect(s.channels, 1);
      expect(await _samples(s), [
        closeTo(-1.0, 1e-6),
        0.0,
        closeTo(0.5, 1e-6),
        closeTo(1.0, 1e-6),
        closeTo(-0.25, 1e-6),
      ]);
    });

    test('float64 values and trailing partial drop', () async {
      final s = WavPcmSource.fromBytes(_wavOf(
        audioFormat: 3,
        bitsPerSample: 64,
        data: _f64([0.1, -0.75, 1.0], trailing: [9, 9]),
      ));
      expect(await _samples(s), [
        closeTo(0.1, 1e-9),
        closeTo(-0.75, 1e-9),
        closeTo(1.0, 1e-9),
      ]);
    });
  });

  group('unsupported formats throw (161-162)', () {
    test('unsupported bits/format combinations throw with detail', () {
      final cases = <(int, int)>[
        (1, 12), // PCM with odd bit depth
        (1, 0),
        (3, 16), // float with 16 bits
        (3, 8),
        (6, 8), // a-law: neither PCM nor float
        (99, 16),
      ];
      for (final (fmt, bits) in cases) {
        final bytes = _wavOf(
            audioFormat: fmt, bitsPerSample: bits, data: [0, 0, 0, 0, 0, 0, 0, 0]);
        expect(
            () => WavPcmSource.fromBytes(bytes),
            throwsA(isA<FormatException>().having((e) => e.message, 'message',
                allOf(contains('unsupported'), contains('format=$fmt'),
                    contains('bits=$bits')))),
            reason: 'format=$fmt bits=$bits');
      }
    });
  });

  group('fromFile (100-101)', () {
    late Directory dir;
    setUp(() async {
      dir = await Directory.systemTemp.createTemp('w207_wav_');
    });
    tearDown(() async {
      if (await dir.exists()) await dir.delete(recursive: true);
    });

    test('reads a WAVE file from disk', () async {
      final path = '${dir.path}/tone.wav';
      await File(path).writeAsBytes(_wavOf(
        bitsPerSample: 24,
        channels: 2,
        sampleRate: 48000,
        data: _int24([4194304, -4194304, 0, 8388607]),
      ));
      final s = await WavPcmSource.fromFile(path);
      expect(s.sampleRate, 48000);
      expect(s.channels, 2);
      expect(await _samples(s), [
        closeTo(0.5, 1e-9),
        closeTo(-0.5, 1e-9),
        0.0,
        closeTo(8388607 / 8388608, 1e-9),
      ]);
    });

    test('missing file propagates FileSystemException', () async {
      await expectLater(WavPcmSource.fromFile('${dir.path}/nope.wav'),
          throwsA(isA<FileSystemException>()));
    });

    test('non-WAVE file on disk throws FormatException', () async {
      final path = '${dir.path}/bad.wav';
      await File(path).writeAsString('not a wave file at all......');
      await expectLater(WavPcmSource.fromFile(path), throwsFormatException);
    });
  });

  group('forPlayback', () {
    test('non-WAVE input returned untouched at 24000 Hz', () {
      for (final input in [
        Uint8List.fromList([1, 2, 3]),
        Uint8List.fromList(_int16([100, -100])),
        Uint8List.fromList(
            [...'RIFF'.codeUnits, 0, 0, 0, 0, ...'WAVX'.codeUnits]),
      ]) {
        final (pcm, rate) = WavPcmSource.forPlayback(input);
        expect(rate, 24000);
        expect(pcm, input);
      }
    });

    test('stereo WAV: only channel zero, sample rate preserved', () {
      // frames: (0.5,-1.0), (-0.25, 1.0)
      final bytes = _wavOf(
        channels: 2,
        sampleRate: 44100,
        data: _int16([16384, -32768, -8192, 32767]),
      );
      final (pcm, rate) = WavPcmSource.forPlayback(bytes);
      expect(rate, 44100);
      final bd = ByteData.sublistView(pcm);
      expect(pcm.length, 4);
      expect(bd.getInt16(0, Endian.little), 16384);
      expect(bd.getInt16(2, Endian.little), -8192);
    });

    test('float samples are clamped to int16 range and rounded', () {
      final bytes = _wavOf(
        audioFormat: 3,
        bitsPerSample: 32,
        sampleRate: 16000,
        data: _f32([2.0, -2.0, 0.5, -0.5, 1.0, 0.49999]),
      );
      final (pcm, rate) = WavPcmSource.forPlayback(bytes);
      expect(rate, 16000);
      final bd = ByteData.sublistView(pcm);
      final vals = [for (var i = 0; i < 6; i++) bd.getInt16(i * 2, Endian.little)];
      expect(vals, [32767, -32768, 16384, -16384, 32767, 16384]);
    });

    test('empty WAV yields empty PCM16', () {
      final (pcm, rate) = WavPcmSource.forPlayback(_wavOf(data: []));
      expect(rate, 44100);
      expect(pcm, isEmpty);
    });
  });
}
