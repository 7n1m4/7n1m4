// SPDX-License-Identifier: MIT

// Edge cases of the PcmSource surface in pcm_source.dart: valid format
// metadata, empty and odd chunk boundaries, stream completion, and the
// absence of range validation. TtsEngine default synthesizeToSource is
// covered by test/tdd/w270_pcm_source_tdd_test.dart; this file targets the
// remaining source-level boundaries only.

import 'dart:async';

import 'package:anima_control/speech/pcm_source.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('PcmSource valid format metadata', () {
    test('standard rates and channel counts stored exactly', () {
      final cases = <(int, int)>[
        (16000, 1),
        (44100, 2),
        (48000, 1),
        (48000, 2),
      ];
      for (final (rate, channels) in cases) {
        final s = MemoryPcmSource(
          sampleRate: rate,
          channels: channels,
          samples: const [0.0],
        );
        expect(s.sampleRate, rate);
        expect(s.channels, channels);
        expect(s, isA<PcmSource>());
      }
    });

  });

  group('MemoryPcmSource stream completion', () {
    test('empty source completes with no values and done fires once', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [],
      );
      final received = <double>[];
      final done = Completer<void>();
      s.open().listen(received.add, onDone: done.complete);
      await done.future;
      expect(received, isEmpty);
    });

    test('done fires exactly once after the final sample', () async {
      final s = MemoryPcmSource(
        sampleRate: 8000,
        channels: 1,
        samples: const [0.25, -0.25],
      );
      final received = <double>[];
      final done = Completer<void>();
      s.open().listen(received.add, onDone: done.complete);
      await done.future;
      expect(received, [0.25, -0.25]);
    });
  });

  group('MemoryPcmSource chunk boundaries', () {
    test('odd sample count passes through unchanged (odd chunk boundary)', () async {
      // channels = 2 (stereo interleaved) with an odd sample count leaves a
      // lone trailing sample with no pair; nothing is trimmed or padded.
      final s = MemoryPcmSource(
        sampleRate: 44100,
        channels: 2,
        samples: const [0.1, 0.2, 0.3, 0.4, 0.5],
      );
      expect(await s.open().toList(), const [0.1, 0.2, 0.3, 0.4, 0.5]);
    });

    test('single sample stream emits exactly one value then completes', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [-1.0],
      );
      final received = <double>[];
      bool done = false;
      await for (final sample in s.open()) {
        received.add(sample);
      }
      done = true;
      expect(received, const [-1.0]);
      expect(done, isTrue);
    });
  });

  group('MemoryPcmSource validation edge cases', () {
    test('zero sampleRate and channels accepted without validation', () async {
      final s = MemoryPcmSource(sampleRate: 0, channels: 0, samples: const []);
      expect(s.sampleRate, 0);
      expect(s.channels, 0);
      expect(await s.open().toList(), isEmpty);
    });

    test('samples outside [-1, 1] pass through unclamped (no validation)', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [-2.0, -1.5, 0.0, 1.5, 2.0, 1e6],
      );
      expect(await s.open().toList(), const [-2.0, -1.5, 0.0, 1.5, 2.0, 1e6]);
    });

    test('open returns an independent fresh stream on each call', () async {
      final s = MemoryPcmSource(
        sampleRate: 16000,
        channels: 1,
        samples: const [0.1, 0.2, 0.3],
      );
      final first = await s.open().toList();
      final second = await s.open().toList();
      expect(first, const [0.1, 0.2, 0.3]);
      expect(second, const [0.1, 0.2, 0.3]);
      // Each open() is independent: draining one does not affect the other.
      final a = s.open();
      final b = s.open();
      expect(await a.take(1).toList(), const [0.1]);
      expect(await b.toList(), const [0.1, 0.2, 0.3]);
    });
  });
}
