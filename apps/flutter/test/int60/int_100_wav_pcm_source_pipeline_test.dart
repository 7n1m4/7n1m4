// SPDX-License-Identifier: MIT

// Deterministic end-to-end coverage of the client-local PCM pipeline:
// `WavPcmSource` (WAVE parsing + decode), `PcmSource` sample streaming,
// `AmplitudeTap` (RMS windowing), and `LipSyncGenerator`/`LipSyncRmsData`
// (client-stamped wire frames). No daemon, no audio device — every case
// feeds synthetic bytes and asserts exact decoded values, RMS levels, and
// wire fields.

import 'dart:math' as math;
import 'dart:typed_data';

import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/speech/speech.dart';

List<int> _le32(int v) => <int>[
      v & 0xFF,
      (v >> 8) & 0xFF,
      (v >> 16) & 0xFF,
      (v >> 24) & 0xFF,
    ];

Uint8List _chunk(String id, List<int> payload) {
  final bytes = Uint8List(8 + payload.length);
  final view = ByteData.sublistView(bytes);
  for (var i = 0; i < id.length; i++) {
    bytes[i] = id.codeUnitAt(i);
  }
  view.setUint32(4, payload.length, Endian.little);
  bytes.setRange(8, 8 + payload.length, Uint8List.fromList(payload));
  return bytes;
}

/// Builds a minimal RIFF/WAVE file: fmt chunk followed by data chunk.
Uint8List _wav({
  required int sampleRate,
  required int channels,
  required int bitsPerSample,
  int audioFormat = 1,
  required Uint8List data,
  bool includeFmt = true,
  int fmtLength = 16,
}) {
  final blockAlign = channels * (bitsPerSample ~/ 8);
  final byteRate = sampleRate * blockAlign;
  final payload = <int>[
    audioFormat & 0xFF,
    audioFormat >> 8,
    channels & 0xFF,
    channels >> 8,
    ..._le32(sampleRate),
    ..._le32(byteRate),
    blockAlign & 0xFF,
    blockAlign >> 8,
    bitsPerSample & 0xFF,
    bitsPerSample >> 8,
  ];

  final chunks = <Uint8List>[];
  if (includeFmt) {
    final fmt = Uint8List(fmtLength);
    for (var i = 0; i < payload.length && i < fmtLength; i++) {
      fmt[i] = payload[i];
    }
    chunks.add(_chunk('fmt ', fmt));
  }
  chunks.add(_chunk('data', data));

  final body = Uint8List.fromList(chunks.expand((c) => c).toList());
  final riff = Uint8List(12 + body.length);
  final view = ByteData.sublistView(riff);
  for (var i = 0; i < 4; i++) {
    riff[i] = 'RIFF'.codeUnitAt(i);
  }
  view.setUint32(4, 4 + body.length, Endian.little);
  for (var i = 0; i < 4; i++) {
    riff[8 + i] = 'WAVE'.codeUnitAt(i);
  }
  riff.setRange(12, 12 + body.length, body);
  return riff;
}

Uint8List _pcm16(List<int> samples) {
  final b = Uint8List(samples.length * 2);
  final view = ByteData.sublistView(b);
  for (var i = 0; i < samples.length; i++) {
    view.setInt16(i * 2, samples[i], Endian.little);
  }
  return b;
}

Uint8List _f32(List<double> samples) {
  final b = Uint8List(samples.length * 4);
  final view = ByteData.sublistView(b);
  for (var i = 0; i < samples.length; i++) {
    view.setFloat32(i * 4, samples[i], Endian.little);
  }
  return b;
}

Future<List<double>> _streamed(WavPcmSource source) => source.open().toList();

List<double> _levels(List<AmplitudeFrame> frames) =>
    frames.whereType<AmplitudeLevel>().map((f) => f.level).toList();

void main() {
  group('int60_wav_pcm_source_pipeline', () {
    test('decodes 16-bit mono WAVE header and samples', () async {
      final bytes = _wav(
        sampleRate: 8000,
        channels: 1,
        bitsPerSample: 16,
        data: _pcm16(<int>[32767, -32768, 16384, 0, -16384]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      expect(source.sampleRate, 8000);
      expect(source.channels, 1);
      final decoded = await _streamed(source);
      expect(decoded, hasLength(5));
      expect(decoded[0], closeTo(1.0, 1e-4));
      expect(decoded[1], closeTo(-1.0, 1e-4));
      expect(decoded[2], closeTo(0.5, 1e-4));
      expect(decoded[3], 0.0);
      expect(decoded[4], closeTo(-0.5, 1e-4));
    });

    test('decodes 16-bit stereo WAVE preserving interleaved channels', () async {
      final bytes = _wav(
        sampleRate: 16000,
        channels: 2,
        bitsPerSample: 16,
        data: _pcm16(<int>[-32768, 10, 32767, 20, 256, 30]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      expect(source.sampleRate, 16000);
      expect(source.channels, 2);
      final stereo = await _streamed(source);
      expect(stereo, hasLength(6));
      expect(stereo[0], closeTo(-1.0, 1e-4));
      expect(stereo[1], closeTo(10 / 32768, 1e-6));
      expect(stereo[2], closeTo(1.0, 1e-4));
      expect(stereo[3], closeTo(20 / 32768, 1e-6));
      expect(stereo[4], closeTo(256 / 32768, 1e-4));
      expect(stereo[5], closeTo(30 / 32768, 1e-6));
    });

    test('decodes 8-bit unsigned PCM WAVE with 128 as silence', () async {
      final bytes = _wav(
        sampleRate: 8000,
        channels: 1,
        bitsPerSample: 8,
        data: Uint8List.fromList(<int>[128, 0, 255]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      expect(source.sampleRate, 8000);
      expect(source.channels, 1);
      expect(await _streamed(source), <double>[0.0, -1.0, 127 / 128]);
    });

    test('decodes 32-bit float WAVE (audioFormat 3)', () async {
      final bytes = _wav(
        sampleRate: 44100,
        channels: 1,
        bitsPerSample: 32,
        audioFormat: 3,
        data: _f32(<double>[0.5, -0.25, 1.0]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      expect(source.sampleRate, 44100);
      expect(source.channels, 1);
      expect(await _streamed(source), <double>[0.5, -0.25, 1.0]);
    });

    test('PCM chunking via open() streams every decoded sample in order',
        () async {
      final bytes = _wav(
        sampleRate: 8000,
        channels: 1,
        bitsPerSample: 16,
        data: _pcm16(<int>[32767, -32768, 16384]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      final streamed = await _streamed(source);
      expect(streamed[0], closeTo(1.0, 1e-4));
      expect(streamed[1], -1.0);
      expect(streamed[2], closeTo(0.5, 1e-4));
      // Re-opening replays the same buffer deterministically.
      expect(await _streamed(source), streamed);
    });

    test('AmplitudeTap RMS over decoded PCM ends with one Done', () async {
      final bytes = _wav(
        sampleRate: 100,
        channels: 1,
        bitsPerSample: 16,
        data: _pcm16(<int>[-19660, -26214]),
      );
      final source = WavPcmSource.fromBytes(bytes);
      final frames = await AmplitudeTap(
        source: source,
        abort: AbortHandle(),
        windowMs: 50,
      ).run().toList();
      // windowSamples = 100 * 50 ~/ 1000 = 5 > 2 samples => single partial tail.
      expect(_levels(frames).single, closeTo(math.sqrt(0.5), 1e-3));
      expect(frames.last, isA<AmplitudeDone>());
      expect(frames.whereType<AmplitudeDone>(), hasLength(1));
    });

    test('LipSyncGenerator emits wire-conformant LipSyncRmsData', () async {
      final now = DateTime.fromMillisecondsSinceEpoch(1700000000123);
      final bytes = _wav(
        sampleRate: 100,
        channels: 1,
        bitsPerSample: 16,
        data: _pcm16(<int>[16384]),
      );
      final generator = LipSyncGenerator(
        actorId: 'character-7',
        source: WavPcmSource.fromBytes(bytes),
        abort: AbortHandle(),
        now: () => now,
      );
      final frames = await generator.frames().toList();
      expect(frames, hasLength(1));
      final f = frames.single;
      expect(f.actorId, 'character-7');
      expect(f.level, closeTo(0.5, 1e-12));
      expect(f.seq, 0);
      expect(f.tsMs, 1700000000123);
      // Wire keys match crates/anima-channel/src/wire.rs exactly.
      final json = f.toJson();
      expect(
        json.keys,
        containsAll(<String>['actor_id', 'level', 'seq', 'ts_ms']),
      );
      final roundTrip = LipSyncRmsData.fromJson(json);
      expect(roundTrip.actorId, 'character-7');
      expect(roundTrip.level, 0.5);
      expect(roundTrip.seq, 0);
      expect(roundTrip.tsMs, 1700000000123);
    });

    test('forPlayback converts WAVE to channel-zero mono PCM16', () {
      final bytes = _wav(
        sampleRate: 24000,
        channels: 2,
        bitsPerSample: 16,
        data: _pcm16(<int>[-32768, 10, 32767, 20]),
      );
      final (pcm, rate) = WavPcmSource.forPlayback(bytes);
      expect(rate, 24000);
      expect(pcm, <int>[0, 128, 255, 127]);
    });

    test('rejects non-WAVE bytes and missing fmt/data chunks', () {
      expect(
        () => WavPcmSource.fromBytes(Uint8List(64)),
        throwsFormatException,
      );
      final headerOnly = Uint8List.fromList(<int>[
        0x52, 0x49, 0x46, 0x46, // RIFF
        0x00, 0x00, 0x00, 0x00,
        0x57, 0x41, 0x56, 0x45, // WAVE
      ]);
      expect(() => WavPcmSource.fromBytes(headerOnly), throwsFormatException);
    });

    test('rejects truncated chunks, short fmt, and unsupported formats', () {
      // Truncated data chunk: declared length larger than remaining bytes.
      final truncated = Uint8List.fromList(<int>[
        0x52, 0x49, 0x46, 0x46, 0x0c, 0x00, 0x00, 0x00,
        0x57, 0x41, 0x56, 0x45,
        0x64, 0x61, 0x74, 0x61, // data
        0x0a, 0x00, 0x00, 0x00, // length 10
        0x01, 0x02, // only 2 bytes present
      ]);
      expect(() => WavPcmSource.fromBytes(truncated), throwsFormatException);

      // Short fmt chunk (< 16 bytes).
      final shortFmt = Uint8List.fromList(<int>[
        0x52, 0x49, 0x46, 0x46, 0x14, 0x00, 0x00, 0x00,
        0x57, 0x41, 0x56, 0x45,
        0x66, 0x6d, 0x74, 0x20, // fmt
        0x08, 0x00, 0x00, 0x00, // length 8
        0x01, 0x00, 0x01, 0x00,
        0x44, 0xac, 0x00, 0x00,
      ]);
      expect(() => WavPcmSource.fromBytes(shortFmt), throwsFormatException);

      // Unsupported audio format (2 = not PCM/float).
      final unsupported = _wav(
        sampleRate: 8000,
        channels: 1,
        bitsPerSample: 16,
        audioFormat: 2,
        data: _pcm16(<int>[1000]),
      );
      expect(() => WavPcmSource.fromBytes(unsupported), throwsFormatException);
    });
  });
}
